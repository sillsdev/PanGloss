//! The edit-ball seam: the spellings within `edits` of a word that the screen answers `yes` for, in one run.

use std::collections::HashSet;
use std::time::Duration;

use pg_cascade::screen::{ball_build, BallOutcome, ScreenReason, StringsStop};
use unicode_normalization::char::canonical_combining_class;

use super::outcome::Tokenized;
use super::{Answerer, ScreenSession};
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

impl ScreenSession {
    /// The survivors around every reading of the typed `word`; `Undecided` or `Stopped` excludes nothing, so the caller keeps screening candidate by candidate.
    pub(super) fn survivors(
        &self,
        word: &str,
        edits: u8,
        alphabet: &Alphabet,
        bounds: &Bounds,
        timeout: Duration,
    ) -> Survivors {
        let started = web_time::Instant::now();
        let mut all: Option<BallSurvivors> = None;
        for reading in readings(word, alphabet.casing()) {
            let left = timeout.saturating_sub(started.elapsed());
            match self.survivors_around(&reading, edits, alphabet, bounds, left) {
                Survivors::Words(found) => match &mut all {
                    Some(held) => held.words.extend(found.words),
                    None => all = Some(found),
                },
                other => return other,
            }
        }
        Survivors::Words(all.expect("a word has a reading"))
    }

    /// The survivors within `edits` of the lowercase NFD `lower`.
    fn survivors_around(
        &self,
        lower: &str,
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
        let Some(word_tokens) = units(lower)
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
        let by_token: std::collections::HashMap<u32, char> =
            ids.iter().map(|(c, t)| (*t, *c)).collect();
        // The same rule `edit1` applies: a unit replaces one of its own bare letter only when it carries its own mark.
        let attested: std::collections::HashSet<&str> = alphabet
            .attested_list()
            .iter()
            .map(String::as_str)
            .collect();
        let classes = std::cell::RefCell::new(std::collections::HashMap::<String, u32>::new());
        let letter = |unit: &[u32]| -> (u32, bool) {
            let text: String = unit.iter().filter_map(|t| by_token.get(t)).collect();
            let mut classes = classes.borrow_mut();
            let next = classes.len() as u32;
            let class = *classes.entry(strip(&text)).or_insert(next);
            (class, attested.contains(text.as_str()))
        };
        let interrupt = bounds.interrupt_within(timeout);
        let mut stop_now = || interrupt.why().is_some();
        let mut stop = |_: u64| interrupt.why().is_some();
        let outcome = {
            let mut guard = screen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.begin_run(bounds.mem_bytes().map(|b| b as u64));
            let ball = match ball_build::edit_ball_stoppable(
                &word_tokens,
                &letters,
                edits,
                guard.byte_budget(),
                &letter,
                &mut stop_now,
            ) {
                Ok(ball) => ball,
                Err(ball_build::BuildStop::ByteCap) => {
                    return Survivors::Undecided(ScreenReason::ByteCap.code().to_string());
                }
                Err(ball_build::BuildStop::Stopped) => return Survivors::Stopped,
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
        let strings = match survivors.strings_stoppable(MAX_SURVIVORS, MAX_TOKENS, &mut stop_now) {
            Ok(strings) => strings,
            Err(StringsStop::Capped) => {
                return Survivors::Undecided(ScreenReason::StateCap.code().to_string());
            }
            Err(StringsStop::Stopped) => return Survivors::Stopped,
        };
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

/// What `suggest` keeps from one ball run: the spellings the screen did not exclude.
#[derive(Debug)]
pub(crate) struct BallFilter {
    words: HashSet<String>,
}

impl BallFilter {
    /// The NFD spellings the screen did not exclude, in arbitrary hash order.
    pub(crate) fn words(&self) -> impl Iterator<Item = &str> {
        self.words.iter().map(String::as_str)
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn empty() -> Self {
        Self {
            words: HashSet::new(),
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
    pub(crate) fn ball_filter(
        &self,
        word: &str,
        edits: u8,
        alphabet: &Alphabet,
        bounds: &Bounds,
        timeout: Duration,
    ) -> Ball {
        if has_virama_and_higher_mark(word, edits, alphabet) {
            return Ball::Undecided(Undecided::Other);
        }
        match self.survivors(word, edits, alphabet, bounds, timeout) {
            Survivors::Stopped => Ball::Stopped,
            Survivors::Undecided(code) if code == ScreenReason::TokenOutsideAlphabet.code() => {
                Ball::Undecided(Undecided::OffAlphabet)
            }
            Survivors::Undecided(code) if code.starts_with("budget.") => {
                Ball::Undecided(Undecided::Capped)
            }
            Survivors::Undecided(_) => Ball::Undecided(Undecided::Other),
            Survivors::Words(found) if edits >= 2 && !found.outside_alphabet.is_empty() => {
                Ball::Undecided(Undecided::OffAlphabet)
            }
            Survivors::Words(found) => Ball::Filter(BallFilter {
                words: found.words.into_iter().collect(),
            }),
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
