//! The outcome rules: a wordform becomes a character-tape token string, or an answer that needs no screen.

use pg_cascade::screen::{Screen, ScreenReason, Screened};
use serde::Serialize;

use super::{Answerer, ScreenSession};
use crate::UnsegmentableAt;

/// The `reason` of a `no` for a wordform the grammar's character table cannot segment, the parser's invalid shape.
const SHAPE_INVALID: &str = "shape.invalid";

/// Why a word or a query is not `no`: the lexicon adds stems, which the grammar-only screen does not read (ADR 0017).
pub(super) const SUPPLIED_ROOTS: &str = "lexicon.supplied-roots";
/// The reason of a `--query` row whose plain screen was not asked: every query already answers `no` for the word.
pub(super) const NOT_ASKED: &str = "screen.not-asked";

/// One wordform's outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Yes,
    No,
    Undecided,
    /// The text policy calls the wordform a non-word, so it was not screened; only a request that names a `casePolicy` gets it.
    Ignored,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Yes => "yes",
            Verdict::No => "no",
            Verdict::Undecided => "undecided",
            Verdict::Ignored => "ignored",
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Wordforms this thread has asked the screen about.
    pub(crate) static ANSWERED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A wordform on the cascade's character tape, or the answer it gets without a screen.
pub(super) enum Tokenized {
    Tokens(Vec<u32>),
    /// The character table cannot segment it: the parser rejects it too.
    InvalidShape(Option<UnsegmentableAt>),
    /// A character is outside the cascade alphabet.
    UnknownCharacter,
    /// The grammar has no surface stratum.
    NoLayers,
}

impl Tokenized {
    /// True when the screen answers this wordform itself: its tokens, or the invalid shape.
    pub(super) fn is_decided(&self) -> bool {
        matches!(self, Tokenized::Tokens(_) | Tokenized::InvalidShape(_))
    }
}

impl ScreenSession {
    /// `None` when the session is refused: every wordform is then undecided with the refusal's code.
    pub(super) fn tokenize(&self, wordform: &str) -> Option<Tokenized> {
        let (Answerer::Screen(_), Some(ids)) = (&self.answerer, &self.char_ids) else {
            return None;
        };
        let Some(surface) = self.grammar.strata.last() else {
            return Some(Tokenized::NoLayers);
        };
        let table = &self.grammar.char_tables[surface.table.0 as usize];
        let nfd = pg_grammar::nfd::nfd(wordform);
        // The parser rejects a shape its character table cannot segment; the screen says so too.
        if let Err(err) = pg_grammar::segment::segment(table, &nfd) {
            return Some(Tokenized::InvalidShape(
                UnsegmentableAt::from_sent_and_nfd_char_index(wordform, err.position),
            ));
        }
        let tokens: Option<Vec<u32>> = nfd.chars().map(|c| ids.get(&c).copied()).collect();
        Some(tokens.map_or(Tokenized::UnknownCharacter, Tokenized::Tokens))
    }

    /// The outcome of one wordform and the code that says why, for a wordform that is not `yes`; with `added_stems` it is never `no`.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn answer(
        &self,
        screen: Option<&mut Screen>,
        wordform: &str,
        added_stems: bool,
    ) -> (Verdict, Option<String>, Option<UnsegmentableAt>) {
        self.answer_with_stop(screen, wordform, added_stems, None)
            .expect("answer passes no stop callback")
    }

    /// Like `answer`, optionally gating `No` verdicts through a supplied non-head witness.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn answer_witnessed(
        &self,
        screen: Option<&mut Screen>,
        wordform: &str,
        added_stems: bool,
        witness: Option<&super::nh_witness::NonHeadWitness>,
        mem_bytes: Option<u64>,
    ) -> (Verdict, Option<String>, Option<UnsegmentableAt>) {
        self.answer_witnessed_with_stop(screen, wordform, added_stems, witness, mem_bytes, None)
            .expect("answer passes no stop callback")
    }

    /// Like `answer`, optionally gating `No` verdicts through a caller-owned forked witness screen.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn answer_witnessed_forked(
        &self,
        screen: Option<&mut Screen>,
        wordform: &str,
        added_stems: bool,
        witness: Option<&mut [Screen]>,
        mem_bytes: Option<u64>,
    ) -> (Verdict, Option<String>, Option<UnsegmentableAt>) {
        let answer = self
            .grammar_answer_with_stop(screen, wordform, None)
            .expect("no stop");
        if answer.0 != Verdict::No {
            return answer;
        }
        if added_stems {
            return (Verdict::Undecided, Some(SUPPLIED_ROOTS.to_string()), None);
        }
        if answer.1.as_deref() == Some(SHAPE_INVALID) {
            return answer;
        }
        if let Some(w) = witness {
            if let Some(Tokenized::Tokens(tokens)) = self.tokenize(wordform) {
                if super::nh_witness::NonHeadWitness::may_match_on(w, &tokens, mem_bytes) {
                    return (Verdict::Undecided, Some(SUPPLIED_ROOTS.to_string()), None);
                }
            }
        }
        answer
    }

    /// Like `answer`, optionally tightening `max_steps` and polling `stop(steps)` cooperatively (`None` when stopped).
    #[cfg(target_arch = "wasm32")]
    pub(super) fn answer_with_stop(
        &self,
        screen: Option<&mut Screen>,
        wordform: &str,
        added_stems: bool,
        limit: Option<(u64, &mut dyn FnMut(u64) -> bool)>,
    ) -> Option<(Verdict, Option<String>, Option<UnsegmentableAt>)> {
        let answer = self.grammar_answer_with_stop(screen, wordform, limit)?;
        if added_stems && answer.0 == Verdict::No {
            return Some((Verdict::Undecided, Some(SUPPLIED_ROOTS.to_string()), None));
        }
        Some(answer)
    }

    /// Like `answer_with_stop`, also gating `No` verdicts through a supplied non-head witness.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn answer_witnessed_with_stop(
        &self,
        screen: Option<&mut Screen>,
        wordform: &str,
        added_stems: bool,
        witness: Option<&super::nh_witness::NonHeadWitness>,
        mem_bytes: Option<u64>,
        mut limit: Option<(u64, &mut dyn FnMut(u64) -> bool)>,
    ) -> Option<(Verdict, Option<String>, Option<UnsegmentableAt>)> {
        let answer = match limit.as_mut() {
            Some((max_steps, stop)) => {
                self.grammar_answer_with_stop(screen, wordform, Some((*max_steps, *stop)))?
            }
            None => self.grammar_answer_with_stop(screen, wordform, None)?,
        };
        if answer.0 != Verdict::No {
            return Some(answer);
        }
        if added_stems {
            return Some((Verdict::Undecided, Some(SUPPLIED_ROOTS.to_string()), None));
        }
        if answer.1.as_deref() == Some(SHAPE_INVALID) {
            return Some(answer);
        }
        if let Some(w) = witness {
            if let Some(Tokenized::Tokens(tokens)) = self.tokenize(wordform) {
                let matched = match limit {
                    Some((max_steps, stop)) => {
                        w.may_match_with_stop(&tokens, mem_bytes, max_steps, stop)?
                    }
                    None => w.may_match(&tokens, mem_bytes),
                };
                if matched {
                    return Some((Verdict::Undecided, Some(SUPPLIED_ROOTS.to_string()), None));
                }
            }
        }
        Some(answer)
    }

    /// `answer_with_stop` by the grammar's own roots.
    fn grammar_answer_with_stop(
        &self,
        screen: Option<&mut Screen>,
        wordform: &str,
        limit: Option<(u64, &mut dyn FnMut(u64) -> bool)>,
    ) -> Option<(Verdict, Option<String>, Option<UnsegmentableAt>)> {
        #[cfg(test)]
        ANSWERED.with(|count| count.set(count.get() + 1));
        let tokenized = self.tokenize(wordform);
        match (&self.answerer, tokenized) {
            (Answerer::Refused(code), _) => Some((Verdict::Undecided, Some(code.clone()), None)),
            (_, Some(Tokenized::NoLayers)) => Some((
                Verdict::Undecided,
                Some(ScreenReason::NoLayers.code().to_string()),
                None,
            )),
            (_, Some(Tokenized::InvalidShape(at))) => {
                Some((Verdict::No, Some(SHAPE_INVALID.to_string()), at))
            }
            (_, Some(Tokenized::UnknownCharacter)) => Some((
                Verdict::Undecided,
                Some(ScreenReason::TokenOutsideAlphabet.code().to_string()),
                None,
            )),
            (Answerer::Screen(_), Some(Tokenized::Tokens(tokens))) => {
                let screen = screen.expect("a screen answerer is run with its screen");
                let screened = match limit {
                    Some((max_steps, stop)) => screen.screen_with_stop(&tokens, max_steps, stop)?,
                    None => screen.screen(&tokens),
                };
                Some(match screened {
                    Screened::Yes => (Verdict::Yes, None, None),
                    Screened::No => (Verdict::No, None, None),
                    Screened::Undecided(reason) => {
                        (Verdict::Undecided, Some(reason.code().to_string()), None)
                    }
                })
            }
            (Answerer::Screen(_), None) => unreachable!("a screen always tokenizes"),
        }
    }
}
