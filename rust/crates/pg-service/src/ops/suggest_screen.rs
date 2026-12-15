//! The grammar screen's place in a `suggest` request: whether it backs the search, and the template stage as a second screen of the candidates the plain screen keeps.

#[cfg(feature = "screen")]
use super::ErrorCode;
use super::{Bounds, Candidate, Duration, ErrorBody, ScreenState, Search, Session};

/// Candidates of this many edits and more go to the template stage after the plain screen (edit 1 is measured in #1285).
pub(super) const STAGE_FROM_EDITS: u8 = 2;

/// The screen's state: `Unavailable` when the session's background build is not done by the request's own deadline; the build goes on.
pub(super) fn screen_state(
    session: &Session,
    bounds: &Bounds,
    timeout: Duration,
) -> Result<ScreenState, ErrorBody> {
    // The screen knows the grammar's own roots only; a supplied root would be screened out of a word it makes valid.
    if session.lexicon_has_roots() {
        return Ok(ScreenState::Unavailable);
    }
    #[cfg(feature = "screen")]
    {
        match session.screen(&bounds.interrupt_within(timeout)) {
            Ok(screen) if screen.refusal().is_some() => Ok(ScreenState::Refused),
            Ok(_) => Ok(ScreenState::Used),
            Err(crate::screen::ScreenWaitError::Interrupted(_)) => Ok(ScreenState::Unavailable),
            Err(crate::screen::ScreenWaitError::BuildFailed(why)) => {
                Err(ErrorBody::new(ErrorCode::Internal, why))
            }
        }
    }
    #[cfg(not(feature = "screen"))]
    {
        let _ = (session, bounds, timeout);
        Ok(ScreenState::Unavailable)
    }
}

impl Search<'_> {
    /// `rejected` with the survivors the template stage also proves unparsable, once the stage is built. A candidate the stage cannot decide, or does not reach, stays in. The stage is a strict refinement of the plain screen, so it only adds No's.
    #[cfg(feature = "screen")]
    pub(super) fn stage_rejects(&self, chunk: &[Candidate], mut rejected: Vec<bool>) -> Vec<bool> {
        use crate::screen::{Verdict, Word};
        let Some(from) = self.stage_from else {
            return rejected;
        };
        if self.screen != ScreenState::Used {
            return rejected;
        }
        let Some(stage) = self.session.stage_screen() else {
            return rejected;
        };
        let words: Vec<Word> = chunk
            .iter()
            .enumerate()
            .filter(|(at, c)| !rejected[*at] && c.edits >= from)
            .map(|(index, c)| Word {
                index,
                wordform: c.word.clone(),
                count: 1,
            })
            .collect();
        if words.is_empty() {
            return rejected;
        }
        let mut dropped = Vec::new();
        let ran = stage.run(
            &words,
            &[],
            1,
            self.bounds.mem_bytes().map(|b| b as u64),
            |_| self.bounds.is_cancelled() || self.remaining().is_zero(),
            |row| {
                if row.outcome == Verdict::No {
                    dropped.push(row.index);
                }
                Ok(())
            },
        );
        // A stage that fails leaves its candidates to the parser; the parser's answer is the truth.
        drop(ran);
        for index in dropped {
            rejected[index] = true;
        }
        rejected
    }

    #[cfg(not(feature = "screen"))]
    pub(super) fn stage_rejects(&self, _chunk: &[Candidate], rejected: Vec<bool>) -> Vec<bool> {
        rejected
    }
}
