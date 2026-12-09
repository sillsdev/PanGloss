//! `suggest`: spelling suggestions for one word, each one verified by the grammar. Wire shape and the search rules:
//! `docs/formats/serve-protocol.md`, "Op `suggest`". The candidates are made by `crate::candidates`; the verdict on
//! each is [`Session::check_word_bounded`] (so its verdict cache), and, on a build with `screen`, a candidate the
//! screen proves unparsable is skipped without a parse. This module owns the request, the language order, the
//! total deadline and what the answer says about how far the search got.

use std::collections::{HashMap, HashSet};
use std::iter::Peekable;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;
use web_time::{Duration, Instant};

use super::check::{judge, validate_languages, Verdicts};
use crate::bounds::Bounds;
use crate::candidates::{self, Alphabet, Candidate, Kind, Tier2};
use crate::envelope::{ErrorBody, OpRequest};
use crate::session::Session;
use crate::verdict::Status;
use crate::StopReason;

const VERSION: u32 = 1;
const REQUEST_FIELDS: [&str; 5] = [
    "word",
    "languages",
    "maxSuggestions",
    "maxEdits",
    "timeoutMs",
];
const ERROR_CODES: [&str; 2] = ["bad_request", "internal"];
/// Longest word, in characters, a request may name; edit candidates grow with its length.
pub const MAX_WORD_CHARS: usize = 64;
/// Most suggestions a request may ask for.
pub const MAX_SUGGESTIONS: u64 = 50;
/// Suggestions when the request names no count.
pub const DEFAULT_SUGGESTIONS: u64 = 10;
/// The largest edit distance.
pub const MAX_EDITS: u64 = 2;
/// Longest total wall clock, in milliseconds.
pub const MAX_TIMEOUT_MS: u64 = 10_000;
/// Total wall clock when the request names none.
pub const DEFAULT_TIMEOUT_MS: u64 = 1_000;
/// Candidates screened and then verified as one batch.
const CHUNK: usize = 64;

/// A `suggest` request.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SuggestRequest {
    /// The misspelled word in NFC, NFD or a mix, answered in NFC; not empty, at most 64 characters.
    pub word: String,
    /// The ordered language set, as in `check`. Absent means the session's own language.
    #[serde(default)]
    pub languages: Option<Vec<String>>,
    /// Most suggestions to return, 1 to 50; absent is 10.
    #[serde(default)]
    pub max_suggestions: Option<u64>,
    /// Most edits from the word, 0 to 2; absent is 2. 0 is case and diacritic variants only.
    #[serde(default)]
    pub max_edits: Option<u64>,
    /// Total wall clock for the whole request in milliseconds, 1 to 10000; absent is 1000.
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

fn out_of_range(field: &str, least: u64, most: u64) -> String {
    format!("\"{field}\" must be an integer from {least} to {most}")
}

impl OpRequest for SuggestRequest {
    fn validate(&self) -> Result<(), String> {
        if self.word.is_empty() {
            return Err("\"word\" must not be empty".to_string());
        }
        let chars = self.word.chars().count();
        if chars > MAX_WORD_CHARS || self.word.chars().any(char::is_whitespace) {
            return Err(format!(
                "\"word\" must be one word of at most {MAX_WORD_CHARS} characters, without spaces; it has {chars}"
            ));
        }
        if let Some(languages) = &self.languages {
            validate_languages("\"languages\"", languages)?;
        }
        let in_range = |field: &str, value: Option<u64>, least, most| match value {
            Some(n) if n < least || n > most => Err(out_of_range(field, least, most)),
            _ => Ok(()),
        };
        in_range("maxSuggestions", self.max_suggestions, 1, MAX_SUGGESTIONS)?;
        in_range("maxEdits", self.max_edits, 0, MAX_EDITS)?;
        in_range("timeoutMs", self.timeout_ms, 1, MAX_TIMEOUT_MS)
    }
}

/// What kind of change a suggestion is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum SuggestionKind {
    /// The word in another case.
    Case,
    /// The word with other diacritics.
    Diacritic,
    /// One to two base-letter edits.
    Edit,
}

/// One suggestion: a word the grammar accepts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Suggestion {
    /// The suggested word, in NFC.
    pub word: String,
    pub kind: SuggestionKind,
    /// Damerau-Levenshtein distance over base letters; case and diacritic variants are 0.
    pub edits: u8,
}

/// What one language's search came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum SuggestStatus {
    /// At least one suggestion.
    Suggestions,
    /// No suggestion; `complete` says whether the search finished.
    None,
    /// The grammar accepts the word, so there is nothing to suggest.
    Accepted,
    /// No language of the request is one this session holds.
    UnknownLanguage,
}

/// One language's answer.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SuggestGroup {
    /// The language searched; for `unknown-language`, the first tag the request named. Absent for a grammar with no writing systems when the request named none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub status: SuggestStatus,
    /// Cheapest first: case, diacritic, edit; then fewest edits; then generation order.
    pub suggestions: Vec<Suggestion>,
    /// True when every candidate the request allowed was tried.
    pub complete: bool,
    /// Why the search stopped early: `deadline`, `cancelled` or `max_suggestions`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
    /// What cut a candidate verification or the candidate list short: `capped`, `capture_capped`, `timed_out`, `diacritic_variants_capped`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<String>,
    /// Candidates the search reached, screened out or verified.
    pub candidates_tried: u64,
    /// Candidates asked of the word verdict.
    pub verified: u64,
    /// Candidates the screen proved unparsable; 0 on a build without it.
    pub screened_out: u64,
}

/// Whether the candidate screen backed the search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ScreenState {
    Used,
    Unavailable,
    Refused,
}

/// Most edits a search makes without the screen.
const MAX_EDITS_WITHOUT_SCREEN: u64 = 1;

/// The screen's state for this session, on this build.
///
/// A first build that the request's cancel or deadline stops is `Unavailable` for this request, which the search's own
/// stop then ends; the build is not kept, so the next request builds again.
fn screen_state(session: &Session, bounds: &Bounds, timeout: Duration) -> ScreenState {
    // The screen knows the grammar's own roots only; a supplied root would be screened out of a word it makes valid.
    if session.lexicon_has_roots() {
        return ScreenState::Unavailable;
    }
    #[cfg(feature = "screen")]
    {
        match session.screen(&bounds.interrupt_within(timeout)) {
            Ok(screen) if screen.refusal().is_some() => ScreenState::Refused,
            Ok(_) => ScreenState::Used,
            Err(_) => ScreenState::Unavailable,
        }
    }
    #[cfg(not(feature = "screen"))]
    {
        let _ = (session, bounds, timeout);
        ScreenState::Unavailable
    }
}

/// The answer to `suggest`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SuggestAnswer {
    /// The word in NFC.
    pub word: String,
    /// `used`, or `unavailable` (a build without the screen) or `refused` (the grammar's layers); the last two cap edits at 1.
    pub screen: ScreenState,
    /// The most edits the search made: `maxEdits` (default 2), at most 1 without the screen.
    pub max_edits_applied: u64,
    /// One group per language tried, in language order.
    pub results: Vec<SuggestGroup>,
}

/// The `interfaces.serveOps.suggest` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "request": REQUEST_FIELDS,
        "statuses": ["suggestions", "none", "accepted", "unknown-language"],
        "kinds": ["case", "diacritic", "edit"],
        "errors": ERROR_CODES,
        "stopReasons": StopReason::codes(&[StopReason::Deadline, StopReason::Cancelled, StopReason::MaxSuggestions]),
        "limits": {
            "maxSuggestions": MAX_SUGGESTIONS,
            "maxEdits": MAX_EDITS,
            "timeoutMs": MAX_TIMEOUT_MS,
            "wordChars": MAX_WORD_CHARS,
            "diacriticVariants": candidates::DIACRITIC_CAP,
            "maxEditsWithoutScreen": MAX_EDITS_WITHOUT_SCREEN,
        },
        "defaults": {"maxSuggestions": DEFAULT_SUGGESTIONS, "maxEdits": MAX_EDITS, "timeoutMs": DEFAULT_TIMEOUT_MS},
        "screenPrefilter": cfg!(feature = "screen"),
    })
}

/// The letters edits draw from: the grammar's segment representations and the project's exemplar characters.
fn alphabet_of(session: &Session) -> Alphabet {
    let mut entries: Vec<&str> = Vec::new();
    for table in &session.grammar().char_tables {
        for (_, def) in table.iter() {
            if def.kind() == pg_grammar::chardef::CharDefKind::Segment {
                entries.extend(def.representations_nfd().iter().map(String::as_str));
            }
        }
    }
    entries.extend(
        session
            .trace_metadata()
            .exemplar_characters
            .iter()
            .map(String::as_str),
    );
    Alphabet::new(entries)
}

fn limit_code(reason: pg_analyzer::LimitReason) -> String {
    serde_json::to_value(reason)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .expect("a limit reason serializes to a string")
}

/// One language's search.
struct Search<'a> {
    session: &'a Session,
    bounds: &'a Bounds,
    screen: ScreenState,
    started: Instant,
    timeout: Duration,
    max: usize,
    found: Vec<Suggestion>,
    limits: Vec<String>,
    tried: u64,
    verified: u64,
    screened_out: u64,
    stop: Option<StopReason>,
    /// `max` was reached while candidates remained.
    more_after_full: bool,
}

impl Search<'_> {
    fn remaining(&self) -> Duration {
        self.timeout.saturating_sub(self.started.elapsed())
    }

    /// Latches why the search must stop now, if it must.
    fn stop_now(&mut self) -> bool {
        if self.stop.is_none() {
            if self.bounds.is_cancelled() {
                self.stop = Some(StopReason::Cancelled);
            } else if self.remaining().is_zero() {
                self.stop = Some(StopReason::Deadline);
            }
        }
        self.stop.is_some()
    }

    fn note(&mut self, limit: String) {
        if !self.limits.contains(&limit) {
            self.limits.push(limit);
        }
    }

    /// The candidates the screen proves unparsable, by position. Anything it cannot say, or does not reach, stays in.
    #[cfg(feature = "screen")]
    fn screen_rejects(&self, chunk: &[Candidate]) -> Vec<bool> {
        use crate::screen::{Verdict, Word};
        let words: Vec<Word> = chunk
            .iter()
            .enumerate()
            .map(|(index, c)| Word {
                index,
                wordform: c.word.clone(),
                count: 1,
            })
            .collect();
        let mut rejected = vec![false; chunk.len()];
        let Ok(screen) = self.session.screen(&pg_cascade::Interrupt::never()) else {
            return rejected;
        };
        let ran = screen.run(
            &words,
            &[],
            1,
            self.bounds.mem_bytes().map(|b| b as u64),
            |_| self.bounds.is_cancelled() || self.remaining().is_zero(),
            |row| {
                if row.outcome == Verdict::No {
                    rejected[row.index] = true;
                }
                Ok(())
            },
        );
        // A screen that fails leaves every candidate to the parser; the parser's answer is the truth.
        drop(ran);
        rejected
    }

    #[cfg(not(feature = "screen"))]
    fn screen_rejects(&self, chunk: &[Candidate]) -> Vec<bool> {
        vec![false; chunk.len()]
    }

    /// Verifies one candidate: `Some(true)` accepted, `Some(false)` not, `None` the search must stop.
    fn verify(&mut self, candidate: &Candidate) -> Option<bool> {
        if self.stop_now() {
            return None;
        }
        let bounds = self.bounds.within(self.remaining());
        let verdict = self.session.check_word_bounded(&candidate.word, &bounds);
        self.verified += 1;
        if verdict.cancelled {
            self.stop = Some(StopReason::Cancelled);
            return None;
        }
        if verdict.timed_out && self.remaining().is_zero() {
            self.stop = Some(StopReason::Deadline);
            return None;
        }
        if verdict.status != Status::Accepted {
            for reason in verdict.limits() {
                if reason != pg_analyzer::LimitReason::InvalidShape {
                    self.note(limit_code(reason));
                }
            }
        }
        Some(verdict.status == Status::Accepted)
    }

    /// One tier of candidates in order. `false` means the search is over (a stop, or `max` suggestions found).
    fn run_tier<I: Iterator<Item = Candidate>>(&mut self, tier: I, later_tiers: bool) -> bool {
        let mut tier: Peekable<I> = tier.peekable();
        loop {
            let chunk: Vec<Candidate> = tier.by_ref().take(CHUNK).collect();
            if chunk.is_empty() {
                return true;
            }
            if self.stop_now() {
                return false;
            }
            let rejected = if self.screen == ScreenState::Used {
                self.screen_rejects(&chunk)
            } else {
                vec![false; chunk.len()]
            };
            for (at, candidate) in chunk.iter().enumerate() {
                if rejected[at] {
                    self.tried += 1;
                    self.screened_out += 1;
                    continue;
                }
                let Some(accepted) = self.verify(candidate) else {
                    return false;
                };
                self.tried += 1;
                if !accepted {
                    continue;
                }
                self.found.push(Suggestion {
                    word: candidate.word.nfc().collect(),
                    kind: match candidate.kind {
                        Kind::Case => SuggestionKind::Case,
                        Kind::Diacritic => SuggestionKind::Diacritic,
                        Kind::Edit => SuggestionKind::Edit,
                    },
                    edits: candidate.edits,
                });
                if self.found.len() >= self.max {
                    self.more_after_full =
                        at + 1 < chunk.len() || tier.peek().is_some() || later_tiers;
                    return false;
                }
            }
        }
    }
}

fn search_language(
    session: &Session,
    request: &SuggestRequest,
    bounds: &Bounds,
    screen: ScreenState,
    started: Instant,
    timeout: Duration,
    language: Option<String>,
) -> SuggestGroup {
    let max = request.max_suggestions.unwrap_or(DEFAULT_SUGGESTIONS) as usize;
    let max_edits = request.max_edits.unwrap_or(MAX_EDITS);
    let mut search = Search {
        session,
        bounds,
        screen,
        started,
        timeout,
        max,
        found: Vec::new(),
        limits: Vec::new(),
        tried: 0,
        verified: 0,
        screened_out: 0,
        stop: None,
        more_after_full: false,
    };
    let group = |search: Search<'_>, status: SuggestStatus| {
        let complete = search.stop.is_none() && !search.more_after_full;
        let stop_reason = match search.stop {
            Some(reason) => Some(reason),
            None if search.more_after_full => Some(StopReason::MaxSuggestions),
            None => None,
        };
        let status = match status {
            SuggestStatus::Accepted => status,
            _ if search.found.is_empty() => SuggestStatus::None,
            _ => SuggestStatus::Suggestions,
        };
        SuggestGroup {
            language: language.clone(),
            status,
            suggestions: search.found,
            complete,
            stop_reason,
            limits: search.limits,
            candidates_tried: search.tried,
            verified: search.verified,
            screened_out: search.screened_out,
        }
    };

    // A word the grammar accepts, as `check` decides it, needs no suggestion.
    let first = bounds.within(search.remaining().max(Duration::from_millis(1)));
    let mut verdicts = Verdicts {
        session,
        bounds: &first,
        seen: HashMap::new(),
        cancelled: false,
    };
    let judged = judge(
        &mut verdicts,
        &request.word,
        super::check::CasePolicy::WrittenThenLower,
    );
    if judged.status == Status::Accepted {
        return group(search, SuggestStatus::Accepted);
    }
    if verdicts.cancelled {
        search.stop = Some(StopReason::Cancelled);
        return group(search, SuggestStatus::None);
    }

    let alphabet = alphabet_of(session);
    let (tier0, capped) = candidates::tier0(&request.word, &alphabet);
    if capped {
        search.note("diacritic_variants_capped".to_string());
    }
    let mut seen: HashSet<String> = tier0.iter().map(|c| c.word.clone()).collect();
    seen.insert(request.word.nfd().collect());
    let status = SuggestStatus::Suggestions;
    if !search.run_tier(tier0.into_iter(), max_edits >= 1) || max_edits == 0 {
        return group(search, status);
    }
    let edit1 = candidates::tier1(&request.word, &alphabet, &mut seen);
    let as_edit = |edits: u8| {
        move |word: String| Candidate {
            word,
            kind: Kind::Edit,
            edits,
        }
    };
    if !search.run_tier(edit1.iter().cloned().map(as_edit(1)), max_edits >= 2) || max_edits == 1 {
        return group(search, status);
    }
    search.run_tier(Tier2::new(&edit1, &alphabet, seen).map(as_edit(2)), false);
    group(search, status)
}

/// Answers one `suggest` request.
pub(crate) fn run(
    session: &Session,
    request: &SuggestRequest,
    bounds: &Bounds,
) -> Result<SuggestAnswer, ErrorBody> {
    let started = Instant::now();
    let normalized = SuggestRequest {
        word: request.word.nfd().collect(),
        ..request.clone()
    };
    let timeout = Duration::from_millis(request.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS));
    let screen = screen_state(session, bounds, timeout);
    let applied = request.max_edits.unwrap_or(MAX_EDITS);
    let applied = if screen == ScreenState::Used {
        applied
    } else {
        applied.min(MAX_EDITS_WITHOUT_SCREEN)
    };
    let normalized = SuggestRequest {
        max_edits: Some(applied),
        ..normalized
    };
    let request = &normalized;
    let order: Vec<Option<&str>> = match &request.languages {
        None => vec![None],
        Some(set) => set.iter().map(|tag| Some(tag.as_str())).collect(),
    };
    let mut held: Vec<Option<String>> = Vec::new();
    for tag in order {
        match tag {
            None => held.push(session.check_language().map(str::to_string)),
            Some(tag) => {
                if let Some(own) = session.held_language(tag) {
                    let own = Some(own.to_string());
                    if !held.contains(&own) {
                        held.push(own);
                    }
                }
            }
        }
    }
    let mut results = Vec::new();
    if held.is_empty() {
        results.push(SuggestGroup {
            language: request.languages.as_ref().and_then(|s| s.first().cloned()),
            status: SuggestStatus::UnknownLanguage,
            suggestions: Vec::new(),
            complete: true,
            stop_reason: None,
            limits: Vec::new(),
            candidates_tried: 0,
            verified: 0,
            screened_out: 0,
        });
    }
    for language in held {
        results.push(search_language(
            session, request, bounds, screen, started, timeout, language,
        ));
    }
    Ok(SuggestAnswer {
        word: request.word.nfc().collect(),
        screen,
        max_edits_applied: applied,
        results,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn describe_lists_the_request_fields_the_schema_has() {
        super::super::tests_support::assert_request_fields::<super::SuggestRequest>(
            &super::REQUEST_FIELDS,
        );
    }
}
