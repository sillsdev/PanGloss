//! Whether the candidate screen backs a `suggest` search, answered at once.

use serde::Serialize;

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
