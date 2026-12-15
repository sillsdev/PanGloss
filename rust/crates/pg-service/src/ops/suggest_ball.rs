//! The ball screen's place in a `suggest` search: when the edit ball is built, kept or dropped, and how it excludes candidates.

use web_time::Duration;

use super::Search;
#[cfg(feature = "screen")]
use super::{ScreenState, StopReason};
use crate::candidates::{Alphabet, Candidate};

impl Search<'_> {
    /// Runs the ball screen, for at most `limit`, ahead of the edit tier that follows. A cancel or the request's own deadline latches the stop; a ball that overran only its `limit`, or cannot decide, leaves the tier on the per-candidate screen.
    #[cfg(feature = "screen")]
    pub(super) fn ball_screen(
        &mut self,
        word: &str,
        alphabet: &Alphabet,
        edits: u8,
        limit: Duration,
    ) {
        use crate::screen::Ball;
        self.ball = None;
        if !self.use_ball || self.screen != ScreenState::Used || self.stop_now() {
            return;
        }
        // `screen_state` built it, so this only reads the kept one.
        let Ok(screen) = self.session.screen(&pg_cascade::Interrupt::never()) else {
            return;
        };
        let budget = limit.min(self.remaining());
        match screen.ball_filter(word, edits, alphabet, self.bounds, budget) {
            Ball::Filter(filter) => self.ball = Some(filter),
            Ball::Undecided(why) => self.ball_note(why.limit_code().to_string()),
            Ball::Stopped => {
                if self.bounds.is_cancelled() {
                    self.stop = Some(StopReason::Cancelled);
                } else if self.remaining().is_zero() {
                    self.stop = Some(StopReason::Deadline);
                } else {
                    self.ball_note("ball_stopped".to_string());
                }
            }
        }
    }

    #[cfg(not(feature = "screen"))]
    pub(super) fn ball_screen(
        &mut self,
        _word: &str,
        _alphabet: &Alphabet,
        _edits: u8,
        _limit: Duration,
    ) {
    }

    /// Reports a ball's `limits` code, or holds it while tier 1.5 builds the edit-2 ball early.
    #[cfg(feature = "screen")]
    pub(super) fn ball_note(&mut self, code: String) {
        if self.hold_notes {
            self.held_notes.push(code);
        } else {
            self.note(code);
        }
    }

    /// Tier 1.5 is about to run. With `keep`, the edit-2 ball is built now and decides this tier and edit 2 (every tier 1.5 word is within two edits); its limits codes wait for edit 2, where they were reported before. Otherwise the ball ends, as a phonetic word need not lie within it.
    pub(super) fn tier_1_5_ball(&mut self, keep: bool, word: &str, alphabet: &Alphabet) {
        #[cfg(feature = "screen")]
        if keep {
            self.hold_notes = true;
            self.ball_screen(word, alphabet, 2, Duration::MAX);
            self.hold_notes = false;
            self.ball_two = true;
            return;
        }
        #[cfg(not(feature = "screen"))]
        let _ = (keep, word, alphabet);
        self.drop_ball();
    }

    /// The ball for edit 2: the one tier 1.5 kept, else a new one.
    pub(super) fn edit_2_ball(&mut self, word: &str, alphabet: &Alphabet) {
        #[cfg(feature = "screen")]
        if self.ball_two {
            for code in std::mem::take(&mut self.held_notes) {
                self.note(code);
            }
            return;
        }
        self.ball_screen(word, alphabet, 2, Duration::MAX);
    }

    /// Ends the ball for the tiers that follow: a phonetic word need not lie within the ball's edit distance, and the ball excludes whatever it does not hold.
    pub(super) fn drop_ball(&mut self) {
        #[cfg(feature = "screen")]
        {
            self.ball = None;
        }
    }

    /// The candidates of an edit tier the ball excludes, by position; `None` without a ball.
    #[cfg(feature = "screen")]
    pub(super) fn ball_rejects(&self, chunk: &[Candidate]) -> Option<Vec<bool>> {
        let ball = self.ball.as_ref()?;
        let Ok(screen) = self.session.screen(&pg_cascade::Interrupt::never()) else {
            return None;
        };
        #[cfg(test)]
        crate::verdict::asked::screened(chunk);
        Some(
            chunk
                .iter()
                .map(|c| screen.ball_excludes(ball, &c.word))
                .collect(),
        )
    }

    #[cfg(not(feature = "screen"))]
    pub(super) fn ball_rejects(&self, _chunk: &[Candidate]) -> Option<Vec<bool>> {
        None
    }
}
