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

use super::check::{judge, judge_dictionary, validate_languages, CasePolicy, Verdicts};
use super::suggest_dictionary;
use crate::bounds::Bounds;
use crate::candidates::{self, Alphabet, Candidate, Kind, Tier2};
use crate::cost_table::{self, CostTable, CostTableWire};
use crate::envelope::{ErrorBody, ErrorCode, OpRequest};
use crate::session::{Session, SpellingSource};
use crate::verdict::Status;
use crate::{ScriptChange, Source, SpellingMark, StopReason};

const VERSION: u32 = 1;
const REQUEST_FIELDS: [&str; 7] = [
    "word",
    "languages",
    "maxSuggestions",
    "maxEdits",
    "timeoutMs",
    "costTable",
    "maxCost",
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
/// The largest `maxCost`: two edits at the table's largest cost.
pub const MAX_MAX_COST: f64 = 2.0 * cost_table::MAX_COST;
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
    /// A `pangloss.costTable/1` document (`docs/formats/cost-table.md`). With it, a grammar group's edit candidates are tried edit-1 first and then edit-2, cheapest first inside each, so the table never lifts an edit-2 word above an edit-1 word. A dictionary group ignores it. Absent means every edit costs 1.0. Every suggestion carries `cost` either way.
    #[serde(default)]
    pub cost_table: Option<Box<CostTableWire>>,
    /// The most total cost an edit candidate may have, 0 to 200; candidates over it are never made. Needs `costTable`. `maxEdits` still counts raw edits.
    #[serde(default)]
    pub max_cost: Option<f64>,
}

fn out_of_range(field: &str, least: u64, most: u64) -> String {
    format!("\"{field}\" must be an integer from {least} to {most}")
}

impl OpRequest for SuggestRequest {
    fn validate(&self) -> Result<(), String> {
        if self.word.is_empty() {
            return Err("\"word\" must not be empty".to_string());
        }
        // The length is the NFC form's, the form every source searches: NFC can lengthen a word (U+FB2C is 3 characters).
        let chars = self.word.nfc().count();
        if chars > MAX_WORD_CHARS || self.word.chars().any(char::is_whitespace) {
            return Err(format!(
                "\"word\" must be one word of at most {MAX_WORD_CHARS} characters in NFC, without spaces; it has {chars}"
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
        in_range("timeoutMs", self.timeout_ms, 1, MAX_TIMEOUT_MS)?;
        if let Some(table) = &self.cost_table {
            table.validate()?;
        }
        match self.max_cost {
            Some(_) if self.cost_table.is_none() => {
                Err("\"maxCost\" needs \"costTable\": without a table every edit costs 1.0, which \"maxEdits\" already bounds".to_string())
            }
            Some(cost) if !cost.is_finite() || !(0.0..=MAX_MAX_COST).contains(&cost) => {
                Err(format!("\"maxCost\" must be a number from 0 to {MAX_MAX_COST}"))
            }
            _ => Ok(()),
        }
    }
}

/// What kind of change a suggestion is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum SuggestionKind {
    /// The word with its wrong-script letters replaced by the letters they look like.
    Script,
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
    /// Damerau-Levenshtein distance over base letters from the word with its wrong-script letters replaced; case, diacritic and script variants are 0.
    pub edits: u8,
    /// The wrong-script letters of the word as sent that this suggestion replaces, which cost nothing. Absent when the word has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<ScriptChange>,
    /// Total cost of the suggestion, always present; lower is better. Case and diacritic variants cost 0. An edit costs the sum of its edits' costs in the request's `costTable`, or 1.0 per edit without one. For a dictionary group `cost` is not a sort key: the pack's order stands.
    #[serde(rename = "cost", serialize_with = "serialize_cost")]
    #[cfg_attr(feature = "schema", schemars(with = "f64"))]
    pub cost_units: u64,
}

fn serialize_cost<S: serde::Serializer>(cost: &u64, out: S) -> Result<S::Ok, S::Error> {
    out.serialize_f64(*cost as f64 / cost_table::UNIT as f64)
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
    /// The language's one spelling source. A `dictionary` group is the pack's own suggestions (Spellbook's order, word breaks last) and its `screenedOut` and `verified` are 0.
    pub source: Source,
    pub status: SuggestStatus,
    /// The most edits this group's search made: for a grammar `maxEdits` (at most 1 without the screen), for a dictionary `maxEdits` capped by the pack manifest's `max_edit_distance`.
    pub max_edits_applied: u64,
    /// A grammar's, by tier (case and diacritic, edit-1, edit-2), then `cost`, then word with a `costTable`, or generation order without one (every edit costs the same inside a tier). A dictionary's: the pack's order with candidates containing whitespace after every single-word candidate.
    pub suggestions: Vec<Suggestion>,
    /// True when every candidate the request allowed was tried.
    pub complete: bool,
    /// Why the search stopped early: `deadline`, `cancelled` or `max_suggestions`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
    /// What cut a candidate verification or the candidate list short: `capped`, `capture_capped`, `timed_out`, `diacritic_variants_capped`; and why an edit tier fell back to screening candidate by candidate: `ball_capped` (a screen cap), `ball_off_alphabet` (the word, or at two edits an alphabet letter, has no tape symbol), `ball_stopped` (the edit-1 ball overran its share of the time) or `ball_undecided`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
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

/// The screen's state: `Unavailable` when the session's background build is not done by the request's own deadline; the build goes on.
fn screen_state(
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

/// The answer to `suggest`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SuggestAnswer {
    /// The word in NFC.
    pub word: String,
    /// `used`, or `unavailable` (a build without the screen) or `refused` (the grammar's layers); the last two cap edits at 1. Describes the grammar screen only: absent when no language of the answer is a grammar's, and a client must not read absence as "slow".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen: Option<ScreenState>,
    /// The most edits any group's search made (each group's own is `results[].maxEditsApplied`).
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
        "sources": ["grammar", "dictionary", "fieldworks"],
        "statuses": ["suggestions", "none", "accepted", "unknown-language"],
        "kinds": ["case", "diacritic", "edit", "script"],
        "errors": ERROR_CODES,
        "stopReasons": StopReason::codes(&[StopReason::Deadline, StopReason::Cancelled, StopReason::MaxSuggestions]),
        "limits": {
            "maxSuggestions": MAX_SUGGESTIONS,
            "maxEdits": MAX_EDITS,
            "timeoutMs": MAX_TIMEOUT_MS,
            "wordChars": MAX_WORD_CHARS,
            "diacriticVariants": candidates::DIACRITIC_CAP,
            "maxEditsWithoutScreen": MAX_EDITS_WITHOUT_SCREEN,
            "maxCost": MAX_MAX_COST,
            "costTableEntries": cost_table::MAX_ENTRIES,
            "costCandidates": candidates::MAX_COSTED_CANDIDATES,
            "costTablesKept": cost_table::KEPT_TABLES,
        },
        "costTable": {
            "schema": cost_table::SCHEMA,
            "schemaVersion": cost_table::SCHEMA_VERSION,
            "sources": ["cldr:<layout>", "keyman:<id>@<version>", "user"],
            "appliesTo": ["grammar"],
        },
        "defaults": {"maxSuggestions": DEFAULT_SUGGESTIONS, "maxEdits": MAX_EDITS, "timeoutMs": DEFAULT_TIMEOUT_MS},
        "screenPrefilter": cfg!(feature = "screen"),
    })
}

/// The letters edits draw from: the grammar's segment representations and the project's exemplar characters.
pub(crate) fn alphabet_of(session: &Session) -> Alphabet {
    #[cfg(not(test))]
    return Alphabet::new(crate::script::entries(session));
    #[cfg(test)]
    {
        let extra = tests::EXTRA_LETTERS.with(|letters| letters.borrow().clone());
        let mut entries = crate::script::entries(session);
        entries.extend(extra.iter().map(String::as_str));
        Alphabet::new(entries)
    }
}

pub(crate) fn limit_code(reason: pg_analyzer::LimitReason) -> String {
    serde_json::to_value(reason)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .expect("a limit reason serializes to a string")
}

/// How the screen backs one search.
#[derive(Clone, Copy)]
struct Screening {
    state: ScreenState,
    /// Whether the edit tiers may use the ball screen; off, they are screened candidate by candidate.
    ball: bool,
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
    /// The word's wrong-script swaps, which every suggestion lists.
    swaps: Vec<ScriptChange>,
    #[cfg(feature = "screen")]
    use_ball: bool,
    /// The ball screen's survivors for the edit tier now running; `None` screens candidate by candidate.
    #[cfg(feature = "screen")]
    ball: Option<crate::screen::BallFilter>,
}

impl<'a> Search<'a> {
    fn new(
        session: &'a Session,
        bounds: &'a Bounds,
        screening: Screening,
        started: Instant,
        timeout: Duration,
        max: usize,
    ) -> Self {
        #[cfg(not(feature = "screen"))]
        let _ = screening.ball;
        Self {
            session,
            bounds,
            screen: screening.state,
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
            swaps: Vec::new(),
            #[cfg(feature = "screen")]
            use_ball: screening.ball,
            #[cfg(feature = "screen")]
            ball: None,
        }
    }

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

    /// Runs the ball screen, for at most `limit`, ahead of the edit tier that follows. A cancel or the request's own deadline latches the stop; a ball that overran only its `limit`, or cannot decide, leaves the tier on the per-candidate screen.
    #[cfg(feature = "screen")]
    fn ball_screen(&mut self, word: &str, alphabet: &Alphabet, edits: u8, limit: Duration) {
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
            Ball::Undecided(why) => self.note(why.limit_code().to_string()),
            Ball::Stopped => {
                if self.bounds.is_cancelled() {
                    self.stop = Some(StopReason::Cancelled);
                } else if self.remaining().is_zero() {
                    self.stop = Some(StopReason::Deadline);
                } else {
                    self.note("ball_stopped".to_string());
                }
            }
        }
    }

    #[cfg(not(feature = "screen"))]
    fn ball_screen(&mut self, _word: &str, _alphabet: &Alphabet, _edits: u8, _limit: Duration) {}

    /// The candidates of an edit tier the ball excludes, by position; `None` without a ball.
    #[cfg(feature = "screen")]
    fn ball_rejects(&self, chunk: &[Candidate]) -> Option<Vec<bool>> {
        let ball = self.ball.as_ref()?;
        let Ok(screen) = self.session.screen(&pg_cascade::Interrupt::never()) else {
            return None;
        };
        Some(
            chunk
                .iter()
                .map(|c| screen.ball_excludes(ball, &c.word))
                .collect(),
        )
    }

    #[cfg(not(feature = "screen"))]
    fn ball_rejects(&self, _chunk: &[Candidate]) -> Option<Vec<bool>> {
        None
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
        // `screen_state` built it, so this only reads the kept one.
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
        // A wordform a person marked incorrect is never a correction.
        let nfd: String = candidate.word.nfd().collect();
        if let Some((SpellingMark::Rejected, _)) = super::check::spelling_mark(
            self.session,
            &nfd,
            super::check::CasePolicy::WrittenThenLower,
        ) {
            return Some(false);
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

    /// The script tier: the word with its wrong-script letters swapped, first when the grammar accepts it. `false` means the search is over.
    fn script_tier(&mut self, mapped: &str) -> bool {
        let candidate = Candidate {
            word: mapped.to_string(),
            kind: Kind::Edit,
            edits: 0,
            cost: 0,
        };
        let Some(accepted) = self.verify(&candidate) else {
            return false;
        };
        self.tried += 1;
        if accepted {
            self.found.push(Suggestion {
                word: mapped.nfc().collect(),
                kind: SuggestionKind::Script,
                edits: 0,
                changes: self.swaps.clone(),
                cost_units: 0,
            });
            if self.found.len() >= self.max {
                self.more_after_full = true;
                return false;
            }
        }
        true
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
            let rejected = if self.screen != ScreenState::Used {
                vec![false; chunk.len()]
            } else if let Some(rejected) = self.ball_rejects(&chunk) {
                rejected
            } else {
                self.screen_rejects(&chunk)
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
                    changes: self.swaps.clone(),
                    cost_units: candidate.cost,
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

/// A request's cost table, compiled, and its `maxCost` in [`cost_table::UNIT`]s.
struct Costing {
    table: std::sync::Arc<CostTable>,
    max_cost: Option<u64>,
}

fn search_language(
    session: &Session,
    sent_request: &SuggestRequest,
    bounds: &Bounds,
    screening: Screening,
    (started, timeout): (Instant, Duration),
    language: Option<String>,
    costing: Option<&Costing>,
) -> SuggestGroup {
    // The search runs on NFD; the word as sent is kept for the positions a wrong-script fix reports.
    let sent = sent_request.word.as_str();
    let max_edits = sent_request.max_edits.unwrap_or(MAX_EDITS);
    let max_edits = if screening.state == ScreenState::Used {
        max_edits
    } else {
        max_edits.min(MAX_EDITS_WITHOUT_SCREEN)
    };
    let request = &SuggestRequest {
        word: sent.nfd().collect(),
        max_edits: Some(max_edits),
        ..sent_request.clone()
    };
    let max = request.max_suggestions.unwrap_or(DEFAULT_SUGGESTIONS) as usize;
    let mut search = Search::new(session, bounds, screening, started, timeout, max);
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
            source: Source::Grammar,
            status,
            max_edits_applied: max_edits,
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
    // A person's FieldWorks mark decides as `check` does: approved needs no fix, rejected gets fixes even if it parses.
    let nfd_word: String = request.word.nfd().collect();
    let mark = super::check::spelling_mark(
        session,
        &nfd_word,
        super::check::CasePolicy::WrittenThenLower,
    );
    let accepted = match mark {
        Some((mark, _)) => mark == SpellingMark::Approved,
        None => {
            judge(
                &mut verdicts,
                &request.word,
                super::check::CasePolicy::WrittenThenLower,
            )
            .status
                == Status::Accepted
        }
    };
    if accepted {
        let mut accepted = group(search, SuggestStatus::Accepted);
        if mark.is_some() {
            accepted.source = Source::Fieldworks;
        }
        return accepted;
    }
    if verdicts.cancelled {
        search.stop = Some(StopReason::Cancelled);
        return group(search, SuggestStatus::None);
    }

    // Wrong-script letters are swapped first; every later tier searches from the swapped word.
    let analysis = session.script_inventory().analyse(sent);
    let swapped = analysis.has_candidate_fix();
    let word: String = if swapped {
        analysis.mapped.nfd().collect()
    } else {
        request.word.clone()
    };
    let status = SuggestStatus::Suggestions;
    if swapped {
        search.swaps = analysis.changes;
        if !search.script_tier(&word) {
            return group(search, status);
        }
    }
    let alphabet = alphabet_of(session);
    let (tier0, capped) = candidates::tier0(&word, &alphabet);
    if capped {
        search.note("diacritic_variants_capped".to_string());
    }
    let mut seen: HashSet<String> = tier0.iter().map(|c| c.word.clone()).collect();
    seen.insert(word.nfd().collect());
    if !search.run_tier(tier0.into_iter(), max_edits >= 1) || max_edits == 0 {
        return group(search, status);
    }
    // Edit 1 is the guaranteed tier: its ball gets half the time left, so one that overruns leaves edit 1 to the per-candidate screen with the rest.
    search.ball_screen(&word, &alphabet, 1, search.remaining() / 2);
    if let Some(costing) = costing {
        // One list, edit-1 before edit-2 and cheapest first inside each tier, so a deadline or `maxSuggestions` cut loses only the last; generation may use half the time so the rest parses.
        let (bounds, generation_ends) = (search.bounds, search.started + search.timeout / 2);
        let pool = candidates::costed(
            &word,
            &alphabet,
            &seen,
            &costing.table,
            candidates::CostLimits {
                max_cost: costing.max_cost,
                max_edits: max_edits as u8,
                cap: candidates::MAX_COSTED_CANDIDATES,
            },
            &mut || bounds.is_cancelled() || Instant::now() >= generation_ends,
        );
        if pool.capped {
            search.note("cost_candidates_capped".to_string());
        }
        if pool.stopped {
            search.note("cost_generation_stopped".to_string());
        }
        let (edit1, edit2): (Vec<Candidate>, Vec<Candidate>) =
            pool.candidates.into_iter().partition(|c| c.edits == 1);
        if !search.run_tier(edit1.into_iter(), !edit2.is_empty()) || edit2.is_empty() {
            return group(search, status);
        }
        search.ball_screen(&word, &alphabet, 2, Duration::MAX);
        search.run_tier(edit2.into_iter(), false);
        return group(search, status);
    }
    let edit1 = candidates::tier1(&word, &alphabet, &mut seen);
    let as_edit = |edits: u8| {
        move |word: String| Candidate {
            word,
            kind: Kind::Edit,
            edits,
            cost: u64::from(edits) * cost_table::UNIT,
        }
    };
    if !search.run_tier(edit1.iter().cloned().map(as_edit(1)), max_edits >= 2) || max_edits == 1 {
        return group(search, status);
    }
    search.ball_screen(&word, &alphabet, 2, Duration::MAX);
    search.run_tier(Tier2::new(&edit1, &alphabet, seen).map(as_edit(2)), false);
    group(search, status)
}

/// One dictionary language's answer: the pack's suggestions, filtered and ranked by `suggest_dictionary`.
fn search_dictionary(
    pack: &pg_analyzer::DictionaryPack,
    request: &SuggestRequest,
    bounds: &Bounds,
    started: Instant,
    timeout: Duration,
    language: String,
) -> Result<SuggestGroup, ErrorBody> {
    let cap = request
        .max_edits
        .unwrap_or(MAX_EDITS)
        .min(pack.max_edit_distance() as u64);
    let max = request.max_suggestions.unwrap_or(DEFAULT_SUGGESTIONS) as usize;
    let word: String = request.word.nfc().collect();
    let group = |status, suggestions, stop_reason: Option<StopReason>, tried| SuggestGroup {
        language: Some(language.clone()),
        source: Source::Dictionary,
        status,
        max_edits_applied: cap,
        suggestions,
        complete: stop_reason.is_none(),
        stop_reason,
        limits: Vec::new(),
        candidates_tried: tried,
        verified: 0,
        screened_out: 0,
    };
    let accepted =
        judge_dictionary(pack, &word, CasePolicy::WrittenThenLower).status == Status::Accepted;
    if accepted {
        return Ok(group(SuggestStatus::Accepted, Vec::new(), None, 0));
    }
    // Spellbook's search cannot be interrupted: a stop is only honest before it starts.
    let stop = if bounds.is_cancelled() {
        Some(StopReason::Cancelled)
    } else if timeout.saturating_sub(started.elapsed()).is_zero() {
        Some(StopReason::Deadline)
    } else {
        None
    };
    if stop.is_some() {
        return Ok(group(SuggestStatus::None, Vec::new(), stop, 0));
    }
    let Some(found) = suggest_dictionary::search(pack, &word, cap, max) else {
        return Err(ErrorBody::new(
            ErrorCode::Internal,
            format!(
                "the dictionary for \"{language}\" refused a word that validation allowed ({} characters)",
                word.chars().count()
            ),
        ));
    };
    // Spellbook cannot be interrupted, so an overrun is reported after the fact with its candidates kept.
    let stop_reason = if started.elapsed() > timeout {
        Some(StopReason::Deadline)
    } else {
        found.more_after_full.then_some(StopReason::MaxSuggestions)
    };
    let status = if found.suggestions.is_empty() {
        SuggestStatus::None
    } else {
        SuggestStatus::Suggestions
    };
    Ok(group(
        status,
        found.suggestions,
        stop_reason,
        found.candidates_tried,
    ))
}

/// Answers one `suggest` request.
pub(crate) fn run(
    session: &Session,
    request: &SuggestRequest,
    bounds: &Bounds,
) -> Result<SuggestAnswer, ErrorBody> {
    run_with(session, request, bounds, true)
}

/// `run`, with the ball screen on or off; off is the candidate-at-a-time path a test compares it with.
fn run_with(
    session: &Session,
    request: &SuggestRequest,
    bounds: &Bounds,
    use_ball: bool,
) -> Result<SuggestAnswer, ErrorBody> {
    let started = Instant::now();
    let timeout = Duration::from_millis(request.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS));
    let order: Vec<Option<&str>> = match &request.languages {
        None => vec![None],
        Some(set) => set.iter().map(|tag| Some(tag.as_str())).collect(),
    };
    let mut held: Vec<(Option<String>, SpellingSource<'_>)> = Vec::new();
    for tag in order {
        let entry = match tag {
            None => Some((
                session.check_language().map(str::to_string),
                SpellingSource::Grammar,
            )),
            Some(tag) => session
                .spelling_source(tag)
                .map(|(own, source)| (Some(own.to_string()), source)),
        };
        if let Some(entry) = entry {
            if !held.iter().any(|(language, _)| *language == entry.0) {
                held.push(entry);
            }
        }
    }
    // The grammar screen is built for a grammar group only; a dictionary-only answer never touches it.
    let screen = (held.is_empty()
        || held
            .iter()
            .any(|(_, source)| matches!(source, SpellingSource::Grammar)))
    .then(|| screen_state(session, bounds, timeout))
    .transpose()?;
    let costing = match &request.cost_table {
        Some(wire) => {
            let table = wire
                .compiled()
                .map_err(|message| ErrorBody::new(ErrorCode::BadRequest, message))?;
            Some(Costing {
                table,
                max_cost: request.max_cost.map(CostTable::units_of),
            })
        }
        None => None,
    };
    let mut results = Vec::new();
    if held.is_empty() {
        results.push(SuggestGroup {
            language: request.languages.as_ref().and_then(|s| s.first().cloned()),
            source: Source::Grammar,
            status: SuggestStatus::UnknownLanguage,
            max_edits_applied: 0,
            suggestions: Vec::new(),
            complete: true,
            stop_reason: None,
            limits: Vec::new(),
            candidates_tried: 0,
            verified: 0,
            screened_out: 0,
        });
    }
    for (language, source) in held {
        results.push(match source {
            SpellingSource::Grammar => search_language(
                session,
                request,
                bounds,
                Screening {
                    state: screen.unwrap_or(ScreenState::Unavailable),
                    ball: use_ball,
                },
                (started, timeout),
                language,
                costing.as_ref(),
            ),
            SpellingSource::Dictionary(pack) => search_dictionary(
                pack,
                request,
                bounds,
                started,
                timeout,
                language.expect("a dictionary has a language"),
            )?,
        });
    }
    let applied = results
        .iter()
        .map(|group| group.max_edits_applied)
        .max()
        .unwrap_or(0);
    Ok(SuggestAnswer {
        word: request.word.nfc().collect(),
        screen,
        max_edits_applied: applied,
        results,
    })
}

#[cfg(test)]
#[path = "suggest_cost_order_tests.rs"]
mod cost_order_tests;

#[cfg(test)]
mod tests {
    thread_local! {
        /// Letters a test adds to the alphabet, as a project's exemplar characters would.
        pub(super) static EXTRA_LETTERS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    #[test]
    fn describe_lists_the_request_fields_the_schema_has() {
        super::super::tests_support::assert_request_fields::<super::SuggestRequest>(
            &super::REQUEST_FIELDS,
        );
    }

    #[test]
    fn a_word_every_route_reaches_is_asked_once() {
        use pg_parse::EngineConfig;
        use serde_json::{json, Value};

        use crate::{CallCtx, CancelToken, Request, Session};

        let xml = include_str!("../../tests/data/wrong-script.xml");
        let session = Session::open_hc_xml(xml, EngineConfig::cli()).unwrap();
        // Cyrillic a in tay: the script tier asks `tay`, and the case and diacritic tier is built on it.
        let sent = "t\u{430}y";
        let line = json!({"id": "s", "op": "suggest", "word": sent, "maxEdits": 0});
        let response = crate::handle(
            &session,
            Request::from_value(line).unwrap(),
            &CallCtx {
                cancel: &CancelToken::new(),
            },
        );
        let answer: Value = serde_json::to_value(response).unwrap();
        let group = &answer["results"][0];
        let alphabet = super::alphabet_of(&session);
        let (tier0, _) = super::candidates::tier0("tay", &alphabet);
        let distinct: std::collections::HashSet<_> = tier0.iter().map(|c| &c.word).collect();
        assert!(
            !distinct.contains(&"tay".to_string()),
            "the swapped word is not its own variant"
        );
        // One for the swapped word, one for each distinct variant of it, none twice.
        assert_eq!(group["candidatesTried"], 1 + distinct.len() as u64);
        assert_eq!(group["suggestions"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn no_candidate_word_is_reached_from_two_tiers() {
        use std::collections::HashSet;

        use unicode_normalization::UnicodeNormalization;

        use crate::candidates::{self, Alphabet, Candidate, Kind, Tier2};
        use crate::cost_table;
        let alphabet = Alphabet::new(["a", "t", "k", "a\u{301}"]);
        let word: String = "Kat".nfd().collect();
        let (tier0, _) = candidates::tier0(&word, &alphabet);
        let mut seen: HashSet<String> = tier0.iter().map(|c| c.word.clone()).collect();
        seen.insert(word.nfd().collect());
        let edit1 = candidates::tier1(&word, &alphabet, &mut seen);
        let mut all: Vec<Candidate> = tier0;
        all.extend(edit1.iter().cloned().map(|word| Candidate {
            word,
            kind: Kind::Edit,
            edits: 1,
            cost: cost_table::UNIT,
        }));
        all.extend(Tier2::new(&edit1, &alphabet, seen).map(|word| Candidate {
            word,
            kind: Kind::Edit,
            edits: 2,
            cost: 2 * cost_table::UNIT,
        }));
        let distinct: HashSet<&String> = all.iter().map(|c| &c.word).collect();
        assert_eq!(
            distinct.len(),
            all.len(),
            "a word is screened and parsed once per request"
        );
        assert!(!distinct.contains(&word));
    }

    #[cfg(feature = "screen")]
    mod screen {
        use pg_cascade::{Interrupt, InterruptReason};
        use pg_parse::EngineConfig;
        use serde_json::{json, Value};

        use super::super::ScreenState;
        use crate::screen::{Verdict, Word};
        use crate::{CallCtx, CancelToken, Request, Session};

        /// One root, `kat`, over the letters a, t and k; the grammar itself does not guess.
        const GRAMMAR: &str = include_str!("../../tests/data/screen-guess-roots-grammar.xml");

        fn guessing(config: EngineConfig) -> Session {
            Session::open_hc_xml(GRAMMAR, config.with_guess(Some(true))).unwrap()
        }

        fn ask(session: &Session, fields: Value) -> Value {
            let mut line = fields;
            line["id"] = json!("s");
            line["op"] = json!("suggest");
            let response = crate::handle(
                session,
                Request::from_value(line).unwrap(),
                &CallCtx {
                    cancel: &CancelToken::new(),
                },
            );
            serde_json::to_value(response).unwrap()
        }

        #[test]
        fn on_a_guessing_session_the_screen_never_says_no_to_a_word_check_accepts() {
            let session = guessing(EngineConfig::cli());
            let screen = session.screen(&Interrupt::never()).unwrap();
            assert!(screen.refusal().is_none(), "the screen is built");
            let mut forms: Vec<String> = Vec::new();
            let letters = ["a", "t", "k"];
            forms.push(String::new());
            let mut frontier = vec![String::new()];
            for _ in 0..4 {
                let mut next = Vec::new();
                for base in &frontier {
                    for l in letters {
                        next.push(format!("{base}{l}"));
                    }
                }
                forms.extend(next.iter().cloned());
                frontier = next;
            }
            forms.retain(|f| !f.is_empty());
            let batch: Vec<Word> = forms
                .iter()
                .enumerate()
                .map(|(index, w)| Word {
                    index,
                    wordform: w.clone(),
                    count: 1,
                })
                .collect();
            let mut no = vec![false; forms.len()];
            screen
                .run(
                    &batch,
                    &[],
                    1,
                    None,
                    |_| false,
                    |row| {
                        if row.outcome == Verdict::No {
                            no[row.index] = true;
                        }
                        Ok(())
                    },
                )
                .unwrap();
            let mut accepted = 0;
            for (i, form) in forms.iter().enumerate() {
                let verdict = session.check_word(
                    form,
                    &CallCtx {
                        cancel: &CancelToken::new(),
                    },
                );
                if verdict.status == crate::Status::Accepted {
                    accepted += 1;
                    assert!(!no[i], "the screen said no to {form}, which check accepts");
                }
            }
            assert_eq!(accepted, 1, "only kat is a word");
            assert!(no.iter().any(|n| *n), "the screen says no to some words");

            // suggest asks that screen, so it is used and edit 2 stays open
            let answer = ask(&session, json!({"word": "kt", "maxEdits": 2}));
            assert_eq!(answer["screen"], "used", "{answer}");
            assert_eq!(answer["maxEditsApplied"], 2, "{answer}");
            assert_eq!(answer["results"][0]["suggestions"][0]["word"], "kat");
        }

        #[test]
        fn a_supplied_root_stands_the_screen_down_on_a_guessing_session_too() {
            let session = guessing(EngineConfig::cli());
            assert_eq!(ask(&session, json!({"word": "tak"}))["screen"], "used");
            let lexicon = session.lexicon().unwrap();
            let signature = lexicon.catalog().signatures()[0].id.clone();
            lexicon
                .add(pg_lexicon::AddRequest {
                    stem: "tak".into(),
                    gloss: String::new(),
                    signatures: vec![signature],
                    expected_revision: None,
                })
                .unwrap();
            let answer = ask(&session, json!({"word": "tk", "maxEdits": 2}));
            assert_eq!(answer["screen"], "unavailable", "{answer}");
            assert_eq!(answer["maxEditsApplied"], 1, "{answer}");
            assert_eq!(
                answer["results"][0]["suggestions"][0]["word"], "tak",
                "{answer}"
            );
        }

        #[test]
        fn a_request_stopped_during_the_build_leaves_it_running_for_the_next_suggest() {
            let session = guessing(EngineConfig::cli());
            let stopped = Interrupt::from_poll(|| Some(InterruptReason::Deadline));
            assert!(matches!(
                session.screen(&stopped),
                Err(crate::screen::ScreenWaitError::Interrupted(
                    InterruptReason::Deadline
                ))
            ));
            let answer = ask(&session, json!({"word": "kt", "maxEdits": 2}));
            assert_eq!(answer["screen"], "used", "{answer}");
            assert_eq!(answer["maxEditsApplied"], 2, "{answer}");
            assert!(session
                .screen(&Interrupt::never())
                .unwrap()
                .refusal()
                .is_none());
        }

        /// The answer as JSON, with the `ball_*` fallback notes, which only the ball side can carry, taken out.
        fn without_ball_notes(answer: &super::super::SuggestAnswer) -> Value {
            let mut value = serde_json::to_value(answer).unwrap();
            for group in value["results"].as_array_mut().unwrap() {
                if let Some(limits) = group.get_mut("limits").and_then(Value::as_array_mut) {
                    limits.retain(|l| !l.as_str().unwrap().starts_with("ball_"));
                }
                if group["limits"].as_array().is_some_and(Vec::is_empty) {
                    group.as_object_mut().unwrap().remove("limits");
                }
            }
            value
        }

        fn request(word: &str, edits: u64) -> super::super::SuggestRequest {
            serde_json::from_value(
                json!({"word": word, "maxEdits": edits, "maxSuggestions": 50, "timeoutMs": 10000}),
            )
            .unwrap()
        }

        #[test]
        fn the_ball_screen_answers_exactly_as_the_candidate_at_a_time_screen() {
            let session = guessing(EngineConfig::cli());
            let mut screened = 0;
            let mut found = 0;
            for word in ["kt", "tak", "akt", "kata", "kakat", "ak", "Kat", "tkta"] {
                for edits in 1..=2u64 {
                    let cancel = CancelToken::new();
                    let bounds = crate::bounds::Bounds::unbounded(&cancel);
                    let req = request(word, edits);
                    let ball = super::super::run_with(&session, &req, &bounds, true).unwrap();
                    let each = super::super::run_with(&session, &req, &bounds, false).unwrap();
                    assert_eq!(ball.screen, Some(ScreenState::Used));
                    // suggestions, order, complete, stop reason and every counter
                    assert_eq!(
                        without_ball_notes(&ball),
                        without_ball_notes(&each),
                        "{word} E={edits}"
                    );
                    assert!(each.results[0].limits.is_empty(), "no ball, no ball notes");
                    screened += ball.results[0].screened_out;
                    found += ball.results[0].suggestions.len();
                }
            }
            assert!(screened > 100, "the screen excluded nothing: {screened}");
            assert!(found > 3, "nothing was suggested: {found}");
        }

        /// The fixture with an accented `a` (two code points in NFD), `ŋ`, and the digraph `ts`, whose lone `s` the character table cannot segment.
        fn marked() -> Session {
            let extra = "<SegmentDefinition id=\"segAcute\"><Representations><Representation>a\u{301}</Representation></Representations>\n          <FeatureValue feature=\"seg6\" symbolValues=\"idA\" /></SegmentDefinition>\n        <SegmentDefinition id=\"segEng\"><Representations><Representation>\u{14b}</Representation></Representations>\n          <FeatureValue feature=\"seg6\" symbolValues=\"idK\" /></SegmentDefinition>\n        <SegmentDefinition id=\"segTs\"><Representations><Representation>ts</Representation></Representations>\n          <FeatureValue feature=\"seg6\" symbolValues=\"idK\" /></SegmentDefinition>\n      </SegmentDefinitions>";
            let xml = GRAMMAR.replacen("</SegmentDefinitions>", extra, 1);
            Session::open_hc_xml(&xml, EngineConfig::cli().with_guess(Some(true))).unwrap()
        }

        #[test]
        fn the_ball_screen_agrees_with_the_per_candidate_screen_on_each_fallback() {
            // `z` is an alphabet letter the grammar has no tape symbol for, as an exemplar character can be.
            super::super::tests::EXTRA_LETTERS.with(|l| *l.borrow_mut() = vec!["z".to_string()]);
            let session = marked();
            let mut screened = 0;
            let mut found = 0;
            let mut noted = 0;
            let words = [
                "k\u{e1}t",   // NFC accent
                "ka\u{301}t", // NFD accent
                "t\u{e1}k",
                "k\u{14b}t", // eng
                "qat",       // a word letter outside the alphabet
                "tsak",      // a digraph; a lone `s` is an invalid shape
                "Kat",
                "ak",
            ];
            for word in words {
                for edits in 1..=2u64 {
                    let cancel = CancelToken::new();
                    let bounds = crate::bounds::Bounds::unbounded(&cancel);
                    let req = request(word, edits);
                    let ball = super::super::run_with(&session, &req, &bounds, true).unwrap();
                    let each = super::super::run_with(&session, &req, &bounds, false).unwrap();
                    assert_eq!(ball.screen, Some(ScreenState::Used));
                    assert_eq!(
                        without_ball_notes(&ball),
                        without_ball_notes(&each),
                        "{word:?} E={edits}"
                    );
                    let notes = &ball.results[0].limits;
                    if ball.results[0].status == super::super::SuggestStatus::Accepted {
                        continue;
                    }
                    if word == "qat" || edits == 2 {
                        // an off-alphabet word at any edit; at two edits the untaped alphabet letter `z`
                        assert!(
                            notes.iter().any(|n| n == "ball_off_alphabet"),
                            "{word:?} E={edits}: {notes:?}"
                        );
                        noted += 1;
                    } else {
                        assert!(
                            !notes.iter().any(|n| n.starts_with("ball_")),
                            "{word:?} E={edits}: {notes:?}"
                        );
                    }
                    screened += ball.results[0].screened_out;
                    found += ball.results[0].suggestions.len();
                }
            }
            super::super::tests::EXTRA_LETTERS.with(|l| l.borrow_mut().clear());
            assert!(screened > 100, "the screen excluded nothing: {screened}");
            assert!(found > 3, "nothing was suggested: {found}");
            assert!(noted >= 6, "the off-alphabet fallback ran {noted} times");
        }

        #[test]
        fn a_wrong_exclusion_makes_the_comparison_go_red() {
            let session = guessing(EngineConfig::cli());
            let cancel = CancelToken::new();
            let bounds = crate::bounds::Bounds::unbounded(&cancel);
            let req = request("kt", 1);
            let each = super::super::run_with(&session, &req, &bounds, false).unwrap();
            let sound = super::super::run_with(&session, &req, &bounds, true).unwrap();
            assert_eq!(without_ball_notes(&sound), without_ball_notes(&each));
            assert_eq!(each.results[0].suggestions[0].word, "kat");
            crate::screen::tests_support_wrong_drop(true);
            let planted = super::super::run_with(&session, &req, &bounds, true).unwrap();
            crate::screen::tests_support_wrong_drop(false);
            assert_ne!(
                without_ball_notes(&planted),
                without_ball_notes(&each),
                "a survivor wrongly excluded must change the answer the comparison reads"
            );
            assert!(planted.results[0].suggestions.is_empty());
        }

        #[test]
        fn a_script_fix_plus_a_typo_is_screened_from_the_swapped_word() {
            use std::collections::HashSet;

            use crate::candidates::{self, Tier2};
            let session = guessing(EngineConfig::cli());
            // Cyrillic a, and a doubled t: the script tier swaps to `katt`, one edit reaches `kat`.
            let sent = "k\u{430}tt";
            let alphabet = alphabet(&session);
            let (tier0, _) = candidates::tier0("katt", &alphabet);
            let mut seen: HashSet<String> = tier0.iter().map(|c| c.word.clone()).collect();
            seen.insert("katt".to_string());
            let edit1 = candidates::tier1("katt", &alphabet, &mut seen);
            let edit2: Vec<String> = Tier2::new(&edit1, &alphabet, seen).collect();
            let mut found = 0;
            for edits in 1..=2u64 {
                let cancel = CancelToken::new();
                let bounds = crate::bounds::Bounds::unbounded(&cancel);
                let req = request(sent, edits);
                let ball = super::super::run_with(&session, &req, &bounds, true).unwrap();
                let each = super::super::run_with(&session, &req, &bounds, false).unwrap();
                assert_eq!(ball.screen, Some(ScreenState::Used));
                assert_eq!(
                    without_ball_notes(&ball),
                    without_ball_notes(&each),
                    "E={edits}"
                );
                let group = &ball.results[0];
                assert!(
                    group.limits.iter().all(|l| !l.starts_with("ball_")),
                    "the ball decided: {:?}",
                    group.limits
                );
                assert!(group.complete);
                let kat = group
                    .suggestions
                    .iter()
                    .find(|s| s.word == "kat")
                    .expect("kat is one edit from the swapped word");
                assert_eq!(kat.edits, 1);
                assert!(!kat.changes.is_empty(), "the swap is listed");
                // The swapped word, every case and diacritic variant, and each edit candidate: one visit each.
                let expected =
                    1 + tier0.len() + edit1.len() + if edits == 2 { edit2.len() } else { 0 };
                for run in [group, &each.results[0]] {
                    assert_eq!(run.candidates_tried, expected as u64, "E={edits}");
                    assert!(run.verified + run.screened_out <= run.candidates_tried);
                }
                assert!(group.screened_out > 0);
                found += group.suggestions.len();
            }
            assert!(found > 1);
        }

        /// A search over the fixture, with the clock and cancel as given.
        fn searching<'a>(
            session: &'a Session,
            bounds: &'a crate::bounds::Bounds,
            timeout: std::time::Duration,
        ) -> super::super::Search<'a> {
            super::super::Search::new(
                session,
                bounds,
                super::super::Screening {
                    state: ScreenState::Used,
                    ball: true,
                },
                web_time::Instant::now(),
                timeout,
                10,
            )
        }

        fn alphabet(session: &Session) -> crate::candidates::Alphabet {
            super::super::alphabet_of(session)
        }

        #[test]
        fn a_ball_that_decides_filters_the_edit_tier() {
            let session = guessing(EngineConfig::cli());
            let cancel = CancelToken::new();
            let bounds = crate::bounds::Bounds::unbounded(&cancel);
            let mut search = searching(&session, &bounds, std::time::Duration::from_secs(60));
            search.ball_screen("kt", &alphabet(&session), 2, std::time::Duration::MAX);
            assert!(search.ball.is_some());
            assert_eq!(search.stop, None);
        }

        #[test]
        fn a_deadline_before_the_ball_keeps_what_was_found_and_stops() {
            let session = guessing(EngineConfig::cli());
            let cancel = CancelToken::new();
            let bounds = crate::bounds::Bounds::unbounded(&cancel);
            let mut search = searching(&session, &bounds, std::time::Duration::ZERO);
            search.found.push(super::super::Suggestion {
                word: "kat".into(),
                kind: super::super::SuggestionKind::Case,
                edits: 0,
                changes: Vec::new(),
                cost_units: 0,
            });
            search.ball_screen("kt", &alphabet(&session), 2, std::time::Duration::MAX);
            assert!(search.ball.is_none());
            assert_eq!(search.stop, Some(crate::StopReason::Deadline));
            assert_eq!(search.found.len(), 1);
        }

        #[test]
        fn a_cancel_before_the_ball_stops_as_cancelled() {
            let session = guessing(EngineConfig::cli());
            let cancel = CancelToken::new();
            cancel.cancel();
            let bounds = crate::bounds::Bounds::unbounded(&cancel);
            let mut search = searching(&session, &bounds, std::time::Duration::from_secs(60));
            search.ball_screen("kt", &alphabet(&session), 1, std::time::Duration::MAX);
            assert!(search.ball.is_none());
            assert_eq!(search.stop, Some(crate::StopReason::Cancelled));
        }

        #[test]
        fn an_edit_1_ball_that_overruns_its_share_leaves_the_tier_to_the_per_candidate_screen() {
            let session = guessing(EngineConfig::cli());
            let cancel = CancelToken::new();
            let bounds = crate::bounds::Bounds::unbounded(&cancel);
            let mut search = searching(&session, &bounds, std::time::Duration::from_secs(60));
            search.ball_screen("kt", &alphabet(&session), 1, std::time::Duration::ZERO);
            assert!(search.ball.is_none());
            assert_eq!(search.stop, None, "the request still has time");
        }

        #[test]
        fn a_stop_during_the_ball_run_is_a_deadline_not_a_filter() {
            // The ball run itself sees a spent clock.
            let session = guessing(EngineConfig::cli());
            let cancel = CancelToken::new();
            let bounds = crate::bounds::Bounds::unbounded(&cancel);
            let screen = session.screen(&Interrupt::never()).unwrap();
            let ball = screen.ball_filter(
                "kt",
                2,
                &alphabet(&session),
                &bounds,
                std::time::Duration::ZERO,
            );
            assert!(matches!(ball, crate::screen::Ball::Stopped), "{ball:?}");
        }

        #[test]
        fn a_guessing_session_with_a_pattern_root_has_a_refused_screen_and_edit_one() {
            let pattern = include_str!("../../tests/data/screen-guess-pattern-grammar.xml");
            let session =
                Session::open_hc_xml(pattern, EngineConfig::cli().with_guess(Some(true))).unwrap();
            let refusal = session
                .screen(&Interrupt::never())
                .unwrap()
                .refusal()
                .expect("a pattern root is refused");
            assert_eq!(refusal.code, "construct.root-natural-class-node");
            let answer = ask(&session, json!({"word": "gad", "maxEdits": 2}));
            assert_eq!(answer["screen"], json!(ScreenState::Refused), "{answer}");
            assert_eq!(answer["maxEditsApplied"], 1, "{answer}");
        }
    }
}
