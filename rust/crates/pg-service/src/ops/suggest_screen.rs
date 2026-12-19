//! Whether the candidate screen backs a `suggest` or `classify` similarity search, answered at once.

use serde::Serialize;
#[cfg(feature = "screen-runtime")]
use web_time::Duration;

#[cfg(feature = "screen-runtime")]
use crate::bounds::Bounds;
#[cfg(feature = "screen-runtime")]
use crate::candidates::Alphabet;
use crate::session::Session;

/// Whether the candidate screen backed the search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum ScreenState {
    /// The grammar screen backed the search.
    Used,
    /// The session's background build is not done; this answer did not wait for it, and a later one finds it.
    Building,
    /// This build has no screen (no `screen` feature).
    Absent,
    /// The grammar's layers are beyond the screen, or the build overran its limit; never retried.
    Refused,
    /// The lexicon holds supplied roots, which the grammar-only screen would wrongly screen out.
    RootsSupplied,
    /// The build thread panicked or could not start.
    Failed,
}

/// The screen's state for `slot_idx` at once: a request never waits for the build, so its whole deadline goes to the search.
pub(super) fn screen_state_of(session: &Session, slot_idx: usize) -> ScreenState {
    // The screen knows the grammar's own roots only; a supplied root would be screened out of a word it makes valid.
    if session.lexicon_has_roots_of(slot_idx) {
        return ScreenState::RootsSupplied;
    }
    #[cfg(feature = "screen-runtime")]
    {
        if !session.has_screen_source_of(slot_idx) {
            return ScreenState::Absent;
        }
        match session.screen_now_of(slot_idx) {
            Ok(Some(screen)) if screen.refusal().is_some() => ScreenState::Refused,
            Ok(Some(_)) => ScreenState::Used,
            Ok(None) | Err(crate::screen::ScreenWaitError::Interrupted(_)) => ScreenState::Building,
            Err(crate::screen::ScreenWaitError::BuildFailed(_)) => ScreenState::Failed,
        }
    }
    #[cfg(not(feature = "screen-runtime"))]
    {
        let _ = session;
        ScreenState::Absent
    }
}

/// Runs the ball filter for `edits` around `word` against a ready screen; `None` if the screen cannot be read.
#[cfg(feature = "screen-runtime")]
pub(super) fn ball_filter_for_words(
    session: &Session,
    slot_idx: usize,
    word: &str,
    edits: u8,
    alphabet: &Alphabet,
    bounds: &Bounds,
    budget: Duration,
) -> Option<crate::screen::Ball> {
    let screen = session
        .screen_of(slot_idx, &pg_cascade::Interrupt::never())
        .ok()?;
    Some(screen.ball_filter(word, edits, alphabet, bounds, budget))
}

/// Marks each NFD word in `words` that the ball filter proves unparsable; `None` if the screen cannot be read.
#[cfg(feature = "screen-runtime")]
pub(super) fn ball_excludes_words<'a>(
    session: &Session,
    slot_idx: usize,
    ball: &crate::screen::BallFilter,
    words: impl Iterator<Item = &'a str>,
) -> Option<Vec<bool>> {
    let screen = session
        .screen_of(slot_idx, &pg_cascade::Interrupt::never())
        .ok()?;
    Some(words.map(|w| screen.ball_excludes(ball, w)).collect())
}

/// Screens a slice of NFD candidate strings; `true` means proven unparsable (`Verdict::No`).
#[cfg(feature = "screen-runtime")]
pub(super) fn screen_rejects_words<'a>(
    session: &Session,
    slot_idx: usize,
    bounds: &Bounds,
    words: impl Iterator<Item = &'a str>,
    len: usize,
    interrupted: impl Fn() -> bool + Sync,
) -> Vec<bool> {
    use crate::screen::{Verdict, Word};
    let entries: Vec<Word> = words
        .enumerate()
        .map(|(index, w)| Word {
            index,
            wordform: w.to_string(),
            count: 1,
        })
        .collect();
    let mut rejected = vec![false; len];
    let Ok(screen) = session.screen_of(slot_idx, &pg_cascade::Interrupt::never()) else {
        return rejected;
    };
    let ran = screen.run_plain(
        &entries,
        1,
        bounds.mem_bytes().map(|b| b as u64),
        |_| interrupted(),
        |row| {
            if row.outcome == Verdict::No {
                rejected[row.index] = true;
            }
            Ok(())
        },
    );
    drop(ran);
    rejected
}

#[cfg(not(feature = "screen-runtime"))]
pub(super) fn screen_rejects_words<'a>(
    _session: &Session,
    _slot_idx: usize,
    _bounds: &crate::bounds::Bounds,
    _words: impl Iterator<Item = &'a str>,
    len: usize,
    _interrupted: impl Fn() -> bool + Sync,
) -> Vec<bool> {
    vec![false; len]
}
