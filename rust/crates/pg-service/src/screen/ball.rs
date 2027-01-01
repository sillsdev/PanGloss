//! The edit-ball seam: the spellings within `edits` of a word that the screen answers `yes` for, in one run.

use std::collections::HashSet;
use std::time::Duration;

use pg_cascade::screen::{
    ball_build, BallOutcome, BallPhase, ScreenReason, StringsStop, SurfaceBallPhase,
    SurfaceBallStop,
};
use unicode_normalization::char::canonical_combining_class;

use super::outcome::Tokenized;
use super::supplied::TopGuard;
use super::{Answerer, ScreenSession, SuppliedOverlay};
use crate::bounds::Bounds;
use crate::candidates::{readings, strip, units, Alphabet};

/// Most survivors one ball lists; a larger answer is undecided, not truncated.
const MAX_SURVIVORS: usize = 200_000;

/// The longest survivor, in tape tokens.
const MAX_TOKENS: usize = 512;

/// What the ball screen found.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Survivors {
    Words(BallSurvivors),
    /// No candidate is excluded: the stable reason code (`docs/formats/screen.md`).
    Undecided(String),
    /// The request was cancelled or ran out of time.
    Stopped,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct BallSurvivors {
    /// NFD survivors in tape-token order, the word itself and its case and diacritic variants included; never the empty string or a shape the character table cannot segment.
    pub words: Vec<String>,
    /// Alphabet units with no tape symbol; candidates using one are not in `words` and stay on the caller's own path.
    pub outside_alphabet: Vec<String>,
}

/// Phase of a ball screen run where a cap or time-slice stop occurred.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BallPhaseCode {
    Build,
    Load,
    Backward,
    BackwardDet,
    Forward,
    ForwardDet,
    Strings,
}

/// Cap kind that stopped a ball phase; `None` in `BallDetail` means the time slice elapsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BallCapKind {
    States,
    Bytes,
    Steps,
    Survivors,
}

/// Phase and cap reason recorded when a ball screen ends capped or stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BallDetail {
    pub(crate) phase: BallPhaseCode,
    pub(crate) cap: Option<BallCapKind>,
}

impl BallDetail {
    /// Stable snake_case `limits` code starting with `ball_`.
    pub(crate) fn limit_code(self) -> &'static str {
        match (self.phase, self.cap) {
            (BallPhaseCode::Build, Some(BallCapKind::Bytes)) => "ball_capped_build_bytes",
            (BallPhaseCode::Build, None) => "ball_stopped_build",
            (BallPhaseCode::Load, Some(BallCapKind::Bytes)) => "ball_capped_load_bytes",
            (BallPhaseCode::Load, Some(BallCapKind::Steps)) => "ball_capped_load_steps",
            (BallPhaseCode::Load, None) => "ball_stopped_load",
            (BallPhaseCode::Backward, Some(BallCapKind::States)) => "ball_capped_backward_states",
            (BallPhaseCode::Backward, Some(BallCapKind::Bytes)) => "ball_capped_backward_bytes",
            (BallPhaseCode::Backward, Some(BallCapKind::Steps)) => "ball_capped_backward_steps",
            (BallPhaseCode::Backward, None) => "ball_stopped_backward",
            (BallPhaseCode::BackwardDet, Some(BallCapKind::Bytes)) => {
                "ball_capped_backward_det_bytes"
            }
            (BallPhaseCode::BackwardDet, Some(BallCapKind::Steps)) => {
                "ball_capped_backward_det_steps"
            }
            (BallPhaseCode::BackwardDet, None) => "ball_stopped_backward_det",
            (BallPhaseCode::Forward, Some(BallCapKind::States)) => "ball_capped_forward_states",
            (BallPhaseCode::Forward, Some(BallCapKind::Bytes)) => "ball_capped_forward_bytes",
            (BallPhaseCode::Forward, Some(BallCapKind::Steps)) => "ball_capped_forward_steps",
            (BallPhaseCode::Forward, None) => "ball_stopped_forward",
            (BallPhaseCode::ForwardDet, Some(BallCapKind::Bytes)) => {
                "ball_capped_forward_det_bytes"
            }
            (BallPhaseCode::ForwardDet, Some(BallCapKind::Steps)) => {
                "ball_capped_forward_det_steps"
            }
            (BallPhaseCode::ForwardDet, None) => "ball_stopped_forward_det",
            (BallPhaseCode::Strings, Some(BallCapKind::Survivors)) => "ball_capped_strings",
            (BallPhaseCode::Strings, None) => "ball_stopped_strings",
            (_, Some(_)) => "ball_capped",
        }
    }
}

fn phase_code(phase: BallPhase) -> BallPhaseCode {
    match phase {
        BallPhase::Load => BallPhaseCode::Load,
        BallPhase::Backward => BallPhaseCode::Backward,
        BallPhase::BackwardDet => BallPhaseCode::BackwardDet,
        BallPhase::Forward => BallPhaseCode::Forward,
        BallPhase::ForwardDet => BallPhaseCode::ForwardDet,
    }
}

fn cap_kind(reason: ScreenReason) -> Option<BallCapKind> {
    match reason {
        ScreenReason::StateCap => Some(BallCapKind::States),
        ScreenReason::ByteCap => Some(BallCapKind::Bytes),
        ScreenReason::StepCap => Some(BallCapKind::Steps),
        _ => None,
    }
}

pub(super) fn surface_stop_detail(
    phase: Option<SurfaceBallPhase>,
    capped: bool,
) -> Option<BallDetail> {
    match phase {
        Some(SurfaceBallPhase::Forward) => Some(BallDetail {
            phase: BallPhaseCode::Forward,
            cap: capped.then_some(BallCapKind::States),
        }),
        Some(SurfaceBallPhase::Strings) => Some(BallDetail {
            phase: BallPhaseCode::Strings,
            cap: capped.then_some(BallCapKind::Survivors),
        }),
        None => None,
    }
}

impl ScreenSession {
    /// The survivors around every reading of the typed `word`; `Undecided` or `Stopped` excludes nothing, so the caller keeps screening candidate by candidate.
    #[cfg(test)]
    pub(super) fn survivors(
        &self,
        word: &str,
        edits: u8,
        alphabet: &Alphabet,
        bounds: &Bounds,
        timeout: Duration,
    ) -> Survivors {
        let base = SuppliedOverlay::None;
        self.survivors_with_detail(word, edits, alphabet, bounds, timeout, &base)
            .0
    }

    /// Runs `survivors` and also returns phase/cap detail when capped or time-stopped.
    pub(super) fn survivors_with_detail(
        &self,
        word: &str,
        edits: u8,
        alphabet: &Alphabet,
        bounds: &Bounds,
        timeout: Duration,
        supplied: &SuppliedOverlay,
    ) -> (Survivors, Option<BallDetail>) {
        let started = web_time::Instant::now();
        let mut all: Option<BallSurvivors> = None;
        for reading in readings(word, alphabet.casing()) {
            let left = timeout.saturating_sub(started.elapsed());
            match self.survivors_around(&reading, edits, alphabet, bounds, left, supplied) {
                (Survivors::Words(found), _) => match &mut all {
                    Some(held) => held.words.extend(found.words),
                    None => all = Some(found),
                },
                other => return other,
            }
        }
        (Survivors::Words(all.expect("a word has a reading")), None)
    }

    /// The survivors within `edits` of the lowercase NFD `lower`.
    fn survivors_around(
        &self,
        lower: &str,
        edits: u8,
        alphabet: &Alphabet,
        bounds: &Bounds,
        timeout: Duration,
        supplied: &SuppliedOverlay,
    ) -> (Survivors, Option<BallDetail>) {
        let (Answerer::Screen(screen), Some(ids)) = (&self.answerer, &self.char_ids) else {
            return (
                Survivors::Undecided(
                    self.refusal
                        .as_ref()
                        .map_or_else(String::new, |r| r.code.clone()),
                ),
                None,
            );
        };
        enum OwnedUnit {
            Tokens(Vec<u32>),
            Off(u32),
        }
        let tokens = |unit: &str| -> Option<Vec<u32>> {
            unit.chars().map(|c| ids.get(&c).copied()).collect()
        };
        let mut owned_units = Vec::new();
        let mut off_texts: Vec<String> = Vec::new();
        let mut off_ids: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
        let mut off_positions = 0usize;
        for unit in units(lower) {
            match tokens(unit) {
                Some(t) => owned_units.push(OwnedUnit::Tokens(t)),
                None => {
                    off_positions += 1;
                    let id = *off_ids.entry(unit.to_string()).or_insert_with(|| {
                        let id = off_texts.len() as u32;
                        off_texts.push(unit.to_string());
                        id
                    });
                    owned_units.push(OwnedUnit::Off(id));
                }
            }
        }
        if off_positions > edits as usize {
            return (
                Survivors::Undecided(ScreenReason::TokenOutsideAlphabet.code().to_string()),
                None,
            );
        }
        let word_units: Vec<ball_build::QueryUnit<'_>> = owned_units
            .iter()
            .map(|u| match u {
                OwnedUnit::Tokens(t) => ball_build::QueryUnit::Tokens(t.as_slice()),
                OwnedUnit::Off(id) => ball_build::QueryUnit::OffAlphabet(*id),
            })
            .collect();
        let mut letters = Vec::new();
        let mut outside_alphabet = Vec::new();
        for unit in alphabet.unit_list() {
            match tokens(unit) {
                Some(t) => letters.push(t),
                None => outside_alphabet.push(unit.clone()),
            }
        }
        let by_token: std::collections::HashMap<u32, char> =
            ids.iter().map(|(c, t)| (*t, *c)).collect();
        // The same rule `edit1` applies: a unit replaces one of its own bare letter only when it carries its own mark.
        let attested: std::collections::HashSet<&str> = alphabet
            .attested_list()
            .iter()
            .map(String::as_str)
            .collect();
        let classes = std::cell::RefCell::new(std::collections::HashMap::<String, u32>::new());
        let letter = |unit: ball_build::QueryUnit<'_>| -> (u32, bool) {
            let text: String = match unit {
                ball_build::QueryUnit::Tokens(toks) => {
                    toks.iter().filter_map(|t| by_token.get(t)).collect()
                }
                ball_build::QueryUnit::OffAlphabet(id) => off_texts[id as usize].clone(),
            };
            let mut classes = classes.borrow_mut();
            let next = classes.len() as u32;
            let class = *classes.entry(strip(&text)).or_insert(next);
            (class, attested.contains(text.as_str()))
        };
        let interrupt = bounds.interrupt_within(timeout);
        let mut stop_now = || interrupt.why().is_some();
        let mut stop = |_: u64| interrupt.why().is_some();
        let (direct_strings, witness_strings) = {
            let mut guard = screen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut forked;
            let target: &mut pg_cascade::screen::Screen = if self.guess_overlay {
                // Non-guessing callers (suggest, classify) never accept guessed roots, so prune without Σ*.
                forked = guard.fork_without_guess_top();
                &mut forked
            } else {
                &mut guard
            };
            target.begin_run(bounds.mem_bytes().map(|b| b as u64));
            let (mut top, unattached) = TopGuard::attach(Some(target), supplied);
            let (false, Some(guard)) = (unattached, top.screen_mut()) else {
                let code = ScreenReason::SuppliedRoots.code().to_string();
                return (Survivors::Undecided(code), None);
            };
            let ball = match ball_build::edit_ball_query_stoppable(
                &word_units,
                &letters,
                edits,
                guard.byte_budget(),
                &letter,
                &mut stop_now,
            ) {
                Ok(ball) => ball,
                Err(ball_build::BuildStop::ByteCap) => {
                    return (
                        Survivors::Undecided(ScreenReason::ByteCap.code().to_string()),
                        Some(BallDetail {
                            phase: BallPhaseCode::Build,
                            cap: Some(BallCapKind::Bytes),
                        }),
                    );
                }
                Err(ball_build::BuildStop::Stopped) => {
                    return (
                        Survivors::Stopped,
                        Some(BallDetail {
                            phase: BallPhaseCode::Build,
                            cap: None,
                        }),
                    );
                }
            };
            let direct = if let Some(res) = guard.surface_survivors_stoppable_with_phase(
                &ball,
                MAX_SURVIVORS,
                MAX_TOKENS,
                &mut stop_now,
            ) {
                Ok(res)
            } else {
                Err(guard.screen_ball_with_phase(&ball, &mut stop))
            };
            #[cfg(not(target_arch = "wasm32"))]
            let witness = if let Some(w) = supplied.nh_witness() {
                match w.ball_strings(
                    &ball,
                    MAX_SURVIVORS,
                    MAX_TOKENS,
                    bounds.mem_bytes().map(|b| b as u64),
                    &mut stop_now,
                ) {
                    Ok(ws) => ws,
                    Err(super::nh_witness::WitnessBallError::Stopped) => {
                        return (
                            Survivors::Stopped,
                            Some(BallDetail {
                                phase: BallPhaseCode::Strings,
                                cap: None,
                            }),
                        );
                    }
                    Err(super::nh_witness::WitnessBallError::Capped) => {
                        return (
                            Survivors::Undecided(ScreenReason::StateCap.code().to_string()),
                            Some(BallDetail {
                                phase: BallPhaseCode::Strings,
                                cap: Some(BallCapKind::Survivors),
                            }),
                        );
                    }
                }
            } else {
                Vec::new()
            };
            #[cfg(target_arch = "wasm32")]
            let witness: Vec<Vec<u32>> = Vec::new();
            (direct, witness)
        };
        let strings = match direct_strings {
            Ok((res, phase)) => match res {
                Ok(strings) => strings,
                Err(SurfaceBallStop::StepCap) => {
                    return (
                        Survivors::Undecided(ScreenReason::StepCap.code().to_string()),
                        Some(BallDetail {
                            phase: BallPhaseCode::Forward,
                            cap: Some(BallCapKind::Steps),
                        }),
                    );
                }
                Err(SurfaceBallStop::ByteCap) => {
                    return (
                        Survivors::Undecided(ScreenReason::ByteCap.code().to_string()),
                        Some(BallDetail {
                            phase: BallPhaseCode::Forward,
                            cap: Some(BallCapKind::Bytes),
                        }),
                    );
                }
                Err(SurfaceBallStop::Capped) => {
                    return (
                        Survivors::Undecided(ScreenReason::StateCap.code().to_string()),
                        surface_stop_detail(phase, true),
                    );
                }
                Err(SurfaceBallStop::Stopped) => {
                    return (Survivors::Stopped, surface_stop_detail(phase, false));
                }
            },
            Err((outcome, phase)) => {
                let survivors = match outcome {
                    BallOutcome::Stopped => {
                        return (
                            Survivors::Stopped,
                            phase.map(|p| BallDetail {
                                phase: phase_code(p),
                                cap: None,
                            }),
                        );
                    }
                    BallOutcome::Undecided(reason) => {
                        let detail = phase.zip(cap_kind(reason)).map(|(p, cap)| BallDetail {
                            phase: phase_code(p),
                            cap: Some(cap),
                        });
                        return (Survivors::Undecided(reason.code().to_string()), detail);
                    }
                    BallOutcome::Survivors(s) => s,
                };
                match survivors.strings_stoppable(MAX_SURVIVORS, MAX_TOKENS, &mut stop_now) {
                    Ok(strings) => strings,
                    Err(StringsStop::Capped) => {
                        return (
                            Survivors::Undecided(ScreenReason::StateCap.code().to_string()),
                            Some(BallDetail {
                                phase: BallPhaseCode::Strings,
                                cap: Some(BallCapKind::Survivors),
                            }),
                        );
                    }
                    Err(StringsStop::Stopped) => {
                        return (
                            Survivors::Stopped,
                            Some(BallDetail {
                                phase: BallPhaseCode::Strings,
                                cap: None,
                            }),
                        );
                    }
                }
            }
        };
        let mut words = HashSet::new();
        for s in strings.into_iter().chain(witness_strings) {
            if s.is_empty() {
                continue;
            }
            let w: String = s.iter().map(|t| by_token[t]).collect();
            if matches!(self.tokenize(&w), Some(Tokenized::Tokens(_))) {
                words.insert(w);
                if words.len() > MAX_SURVIVORS {
                    return (
                        Survivors::Undecided(ScreenReason::StateCap.code().to_string()),
                        Some(BallDetail {
                            phase: BallPhaseCode::Strings,
                            cap: Some(BallCapKind::Survivors),
                        }),
                    );
                }
            }
        }
        (
            Survivors::Words(BallSurvivors {
                words: words.into_iter().collect(),
                outside_alphabet,
            }),
            None,
        )
    }
}

/// What `suggest` keeps from one ball run: the spellings the screen did not exclude.
#[derive(Debug)]
pub(crate) struct BallFilter {
    words: HashSet<String>,
    /// The top layer the run screened under; the filter excludes nothing a later one adds.
    supplied: SuppliedOverlay,
}

impl BallFilter {
    /// The NFD spellings the screen did not exclude, in arbitrary hash order.
    pub(crate) fn words(&self) -> impl Iterator<Item = &str> {
        self.words.iter().map(String::as_str)
    }

    /// Whether the run that built this filter screened under `supplied`'s top layer.
    pub(crate) fn screened_under(&self, supplied: &SuppliedOverlay) -> bool {
        self.supplied.same_top(supplied)
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn empty() -> Self {
        Self {
            words: HashSet::new(),
            supplied: SuppliedOverlay::None,
        }
    }
}

/// Why a ball excluded nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Undecided {
    /// A state, byte, step or survivor cap.
    Capped,
    /// The word, or at two edits an alphabet letter, has no tape symbol.
    OffAlphabet,
    /// The screen would not answer for another reason.
    Other,
}

impl Undecided {
    /// The `limits` code `suggest` reports for it.
    pub(crate) fn limit_code(self) -> &'static str {
        match self {
            Undecided::Capped => "ball_capped",
            Undecided::OffAlphabet => "ball_off_alphabet",
            Undecided::Other => "ball_undecided",
        }
    }
}

/// One ball run as `suggest` reads it.
#[derive(Debug)]
pub(crate) enum Ball {
    Filter(BallFilter),
    /// Nothing is excluded: the caller screens candidate by candidate.
    Undecided(Undecided),
    /// The request was cancelled or ran out of time.
    Stopped,
}

fn mark_classes(s: &str) -> (bool, bool) {
    let (mut virama, mut higher) = (false, false);
    for c in s.chars() {
        let ccc = canonical_combining_class(c);
        if ccc == 9 {
            virama = true;
        } else if ccc > 9 {
            higher = true;
        }
        if virama && higher {
            break;
        }
    }
    (virama, higher)
}

// A standalone virama (ccc=9) following a ccc>9 mark can reorder in NFD, which raw token balls do not model.
fn has_virama_and_higher_mark(word: &str, edits: u8, alphabet: &Alphabet) -> bool {
    if edits == 0 {
        return false;
    }
    let (mut alpha_virama, mut alpha_higher) = (false, false);
    for u in alphabet.unit_list() {
        let (v, h) = mark_classes(u);
        alpha_virama |= v;
        alpha_higher |= h;
        if alpha_virama && alpha_higher {
            break;
        }
    }
    readings(word, alphabet.casing()).iter().any(|r| {
        let (word_virama, word_higher) = mark_classes(r);
        if edits >= 2 {
            (word_virama || alpha_virama) && (word_higher || alpha_higher)
        } else {
            (word_virama && word_higher)
                || (word_virama && alpha_higher)
                || (word_higher && alpha_virama)
        }
    })
}

impl ScreenSession {
    /// The ball of `word` within `edits`; undecided, never a filter, when it cannot exclude losslessly.
    #[cfg(test)]
    pub(crate) fn ball_filter(
        &self,
        word: &str,
        edits: u8,
        alphabet: &Alphabet,
        bounds: &Bounds,
        timeout: Duration,
    ) -> Ball {
        let base = SuppliedOverlay::None;
        self.ball_filter_with_detail(word, edits, alphabet, bounds, timeout, &base)
            .0
    }

    /// Runs `ball_filter` and also returns phase/cap detail when capped or time-stopped.
    pub(crate) fn ball_filter_with_detail(
        &self,
        word: &str,
        edits: u8,
        alphabet: &Alphabet,
        bounds: &Bounds,
        timeout: Duration,
        supplied: &SuppliedOverlay,
    ) -> (Ball, Option<BallDetail>) {
        if has_virama_and_higher_mark(word, edits, alphabet) {
            return (Ball::Undecided(Undecided::Other), None);
        }
        match self.survivors_with_detail(word, edits, alphabet, bounds, timeout, supplied) {
            (Survivors::Stopped, detail) => (Ball::Stopped, detail),
            (Survivors::Undecided(code), _)
                if code == ScreenReason::TokenOutsideAlphabet.code() =>
            {
                (Ball::Undecided(Undecided::OffAlphabet), None)
            }
            (Survivors::Undecided(code), detail) if code.starts_with("budget.") => {
                (Ball::Undecided(Undecided::Capped), detail)
            }
            (Survivors::Undecided(_), _) => (Ball::Undecided(Undecided::Other), None),
            (Survivors::Words(found), _) if edits >= 2 && !found.outside_alphabet.is_empty() => {
                (Ball::Undecided(Undecided::OffAlphabet), None)
            }
            (Survivors::Words(found), _) => (
                Ball::Filter(BallFilter {
                    words: found.words.into_iter().collect(),
                    supplied: supplied.clone(),
                }),
                None,
            ),
        }
    }

    /// True when the screen proves `candidate` unparsable; a candidate it cannot read stays in.
    pub(crate) fn ball_excludes(&self, filter: &BallFilter, candidate: &str) -> bool {
        debug_assert!(
            unicode_normalization::is_nfd(candidate),
            "candidates are NFD"
        );
        #[cfg(test)]
        if tests_support::WRONG_DROP.with(std::cell::Cell::get) && filter.words.contains(candidate)
        {
            return true;
        }
        self.tokenize(candidate).is_some_and(|t| t.is_decided())
            && !filter.words.contains(candidate)
    }
}

/// A planted fault for the tests that prove a wrong exclusion is caught.
#[cfg(test)]
pub(crate) mod tests_support {
    thread_local! {
        /// While set, `ball_excludes` also excludes every survivor.
        pub(crate) static WRONG_DROP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
}
