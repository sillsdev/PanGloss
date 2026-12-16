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
use super::suggest_screen::screen_state;
use super::{suggest_dictionary, suggest_words};
use crate::bounds::Bounds;
use crate::candidates::{self, Alphabet, Candidate, Kind, Tier2};
use crate::cost_table::{self, CostTable, CostTableWire};
use crate::envelope::{ErrorBody, ErrorCode, OpRequest};
use crate::session::{Session, SpellingSource};
use crate::verdict::Status;
use crate::{ScriptChange, Source, StopReason};

const VERSION: u32 = 1;
const REQUEST_FIELDS: [&str; 9] = [
    "word",
    "languages",
    "maxSuggestions",
    "maxEdits",
    "timeoutMs",
    "costTable",
    "maxCost",
    "firstAnswerMs",
    "maxCandidates",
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
/// The largest `maxCandidates`.
pub const MAX_CANDIDATES: u64 = 1_000_000_000;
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
    /// Ask for a first answer: after this many milliseconds, if the search is still running, a `partial` frame carries the suggestions found so far (at most `maxSuggestions` per language), `stage` 1, and the final `result` (`stage` 2) follows for the same `id`. Replace the partial's list with the final one, never append: with a `costTable` the final may re-cost, reorder and drop edit-1 suggestions the partial showed; without one each partial list is a prefix of the final. 1 to 9999 and less than `timeoutMs`. Absent means one response. `ready.suggestStaging` says what PanGloss recommends.
    #[serde(default)]
    pub first_answer_ms: Option<u64>,
    /// A work bound that does not depend on the clock: the search stops with `work_limit` once it has tried this many candidates, and a `costTable` pool stops making edit-2 candidates once it has made this many edits. 1 to 1000000000; absent is no bound. The deterministic counterpart of `timeoutMs`: the same request gives the same answer on every run, which the clock cannot promise. `maxWork` is not this bound; it bounds each candidate's verification.
    #[serde(default)]
    pub max_candidates: Option<u64>,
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
        in_range("maxCandidates", self.max_candidates, 1, MAX_CANDIDATES)?;
        if let Some(table) = &self.cost_table {
            table.validate()?;
        }
        if let Some(first) = self.first_answer_ms {
            let timeout = self.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
            if first < 1 || first >= timeout {
                return Err(format!(
                    "\"firstAnswerMs\" must be an integer from 1 to one less than \"timeoutMs\" ({timeout})"
                ));
            }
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
    /// Who vouches for the word when a person does: `wordlist` (their accepted list) or `fieldworks` (a FieldWorks `correct` mark). Absent for a word the grammar or the dictionary found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    /// Total cost of the suggestion, always present; lower is better. Case and diacritic variants cost 0. An edit costs the sum of its edits' costs in the request's `costTable`, or 1.0 per edit without one. With a `costTable` an edit-k suggestion costs at least the largest cost among the edit-(k-1) suggestions in the answer (the tier floor), so sorting by `cost` gives the order sent. For a dictionary group `cost` is not a sort key: the pack's order stands.
    #[serde(rename = "cost", serialize_with = "serialize_cost")]
    #[cfg_attr(feature = "schema", schemars(with = "f64"))]
    pub cost_units: u64,
    /// What the training counts the search held add to `cost_units` when a reply is ranked; 0 with none. Never sent.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub(crate) penalty_units: u64,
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
    /// A person asked for this word not to be flagged; nothing is offered for it.
    Ignored,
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
    /// Why the search stopped early: `deadline`, `cancelled`, `max_suggestions`, or `work_limit` (the request's `maxCandidates` candidates were tried or made, or a `costTable` request's candidate pool reached its cap, `cost_candidates_capped`). A pool whose generation ran out of time (`cost_generation_stopped`) says `deadline`, or `cancelled` after a cancel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
    /// What cut a candidate verification or the candidate list short: `capped`, `capture_capped`, `timed_out`, `diacritic_variants_capped`, `cost_candidates_capped` (the candidate pool of a `costTable` request reached its cap) and `cost_generation_stopped` (edit-2 generation ran out of half the time left once edit-1 was verified, was cancelled, or made `maxCandidates` edits); and why an edit tier fell back to screening candidate by candidate: `ball_capped` (a screen cap), `ball_off_alphabet` (the word, or at two edits an alphabet letter, has no tape symbol), `ball_stopped` (the edit-1 ball overran its share of the time) or `ball_undecided`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<String>,
    /// Candidates the search reached, screened out or verified.
    pub candidates_tried: u64,
    /// Candidates asked of the word verdict.
    pub verified: u64,
    /// Candidates the screen proved unparsable; 0 on a build without it.
    pub screened_out: u64,
    /// The edit candidates a `costTable` search generated and priced (each with one table lookup), edit-1 once and edit-2 after it: the count `maxCandidates` bounds (not parse `workSteps`, which are matcher steps). A measurement, absent without a `costTable`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub candidates_made: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

pub use super::suggest_screen::ScreenState;

/// Most edits a search makes without the screen.
const MAX_EDITS_WITHOUT_SCREEN: u64 = 1;

/// The answer to `suggest`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SuggestAnswer {
    /// The word in NFC.
    pub word: String,
    /// Why the screen did or did not back the search: `used`, or `building` (the background build is not done; the answer did not wait), `absent` (a build without the screen), `refused` (the grammar's layers), `rootsSupplied` (the lexicon holds supplied roots) or `failed` (the build thread died); every state but `used` caps edits at 1. Describes the grammar screen only: absent when no language of the answer is a grammar's, and a client must not read absence as "slow".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen: Option<ScreenState>,
    /// The most edits any group's search made (each group's own is `results[].maxEditsApplied`).
    pub max_edits_applied: u64,
    /// One group per language tried, in language order.
    pub results: Vec<SuggestGroup>,
    /// 1 on a `partial` frame, 2 on the final `result` of a request that sent `firstAnswerMs`; absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage: Option<u8>,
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
        "stopReasons": StopReason::codes(&[StopReason::Deadline, StopReason::Cancelled, StopReason::MaxSuggestions, StopReason::WorkLimit, StopReason::Stage]),
        "stages": true,
        "stageBound": if cfg!(target_arch = "wasm32") { "poll" } else { "timer" },
        "limits": {
            "maxSuggestions": MAX_SUGGESTIONS,
            "maxEdits": MAX_EDITS,
            "timeoutMs": MAX_TIMEOUT_MS,
            "wordChars": MAX_WORD_CHARS,
            "diacriticVariants": candidates::DIACRITIC_CAP,
            "attestedUnits": candidates::ATTESTED_CAP,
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

/// The letters edits draw from: the grammar's segment representations, the project's exemplar characters, and the letter-plus-mark units its own forms use.
pub(crate) fn alphabet_of(session: &Session) -> std::borrow::Cow<'_, Alphabet> {
    #[cfg(not(test))]
    return std::borrow::Cow::Borrowed(session.alphabet());
    #[cfg(test)]
    {
        let extra = tests::EXTRA_LETTERS.with(|letters| letters.borrow().clone());
        let mut entries = crate::script::entries(session);
        entries.extend(extra.iter().map(String::as_str));
        std::borrow::Cow::Owned(Alphabet::with_attested(
            entries,
            crate::script::lexicon_forms(session),
        ))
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
struct Screening<'a> {
    /// The request's first-answer state, when it asked for one and the call can carry it.
    stage: Option<&'a stage::Stage>,
    state: ScreenState,
    /// Whether the edit tiers may use the ball screen; off, they are screened candidate by candidate.
    ball: bool,
    /// The training counts this request holds, taken once for its key, its search and its ranking.
    training: Option<&'a crate::morpheme_stats::Training>,
}

/// One language's search.
struct Search<'a> {
    session: &'a Session,
    bounds: &'a Bounds,
    /// The language this group searches, whose marks a candidate is checked against.
    language: Option<String>,
    screen: ScreenState,
    started: Instant,
    timeout: Duration,
    max: usize,
    found: Vec<Suggestion>,
    limits: Vec<String>,
    tried: u64,
    /// The request's `maxCandidates`.
    work: Option<u64>,
    verified: u64,
    screened_out: u64,
    made: u64,
    stop: Option<StopReason>,
    /// Why the cost pool lost candidates (its generation was cut, or it reached its cap), when it did: the answer is then incomplete, as the uncosted lazy edit-2 tier's is when its deadline passes.
    pool_cut: Option<StopReason>,
    /// `max` was reached while candidates remained.
    more_after_full: bool,
    /// While set, reaching `max` stops a tier only at a candidate costing less than this, which no later raise of a cost can overtake; anything else is resolved after the tier.
    settle: Option<u64>,
    /// The word's wrong-script swaps, which every suggestion lists.
    swaps: Vec<ScriptChange>,
    /// The first-answer state, when the request asked for one.
    stage: Option<&'a stage::Stage>,
    /// The training counts the request holds.
    training: Option<&'a crate::morpheme_stats::Training>,
    /// What they add for the candidate `verify` accepted last.
    penalty: u64,
    /// The edits this group's search makes, for a snapshot's `maxEditsApplied`.
    max_edits: u64,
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
        screening: Screening<'a>,
        started: Instant,
        timeout: Duration,
        max: usize,
    ) -> Self {
        #[cfg(not(feature = "screen"))]
        let _ = screening.ball;
        Self {
            session,
            bounds,
            language: None,
            screen: screening.state,
            started,
            timeout,
            max,
            found: Vec::new(),
            limits: Vec::new(),
            tried: 0,
            work: None,
            verified: 0,
            screened_out: 0,
            made: 0,
            stop: None,
            pool_cut: None,
            more_after_full: false,
            settle: None,
            swaps: Vec::new(),
            stage: screening.stage,
            training: screening.training,
            penalty: 0,
            max_edits: 0,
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
        if let Some(stage) = self.stage {
            if stage.due() {
                stage.publish(self.snapshot());
                stage.emit();
            }
        }
        if self.stop.is_none() {
            if self.bounds.is_cancelled() {
                self.stop = Some(StopReason::Cancelled);
            } else if self.remaining().is_zero() {
                self.stop = Some(StopReason::Deadline);
            } else if self.work.is_some_and(|w| self.tried >= w) {
                self.stop = Some(StopReason::WorkLimit);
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
        // A wordform a person marked incorrect or ignored is never a correction.
        if super::check::never_offered(self.bounds, self.language.as_deref(), &candidate.word) {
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
        if let (Some(training), Status::Accepted) = (self.training, verdict.status) {
            self.penalty = rank::penalty_of(training, &verdict);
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
                source: None,
                cost_units: 0,
                penalty_units: std::mem::take(&mut self.penalty),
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
            if self.stop_now() {
                return false;
            }
            let chunk: Vec<Candidate> = tier.by_ref().take(CHUNK).collect();
            if chunk.is_empty() {
                return true;
            }
            self.publish();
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
                    source: None,
                    cost_units: candidate.cost,
                    penalty_units: std::mem::take(&mut self.penalty),
                });
                self.publish();
                if self.found.len() >= self.max {
                    let last = at + 1 == chunk.len() && tier.peek().is_none();
                    if self
                        .settle
                        .is_some_and(|limit| last || candidate.cost >= limit)
                    {
                        continue;
                    }
                    self.more_after_full =
                        at + 1 < chunk.len() || tier.peek().is_some() || later_tiers;
                    return false;
                }
            }
        }
    }
}

#[path = "suggest_costed.rs"]
mod costed;

/// A request's cost table, compiled, and its `maxCost` in [`cost_table::UNIT`]s.
struct Costing {
    table: std::sync::Arc<CostTable>,
    max_cost: Option<u64>,
    /// How many edit-2 candidates the pool keeps; a test shrinks it.
    pool_cap: usize,
}

/// With a `costTable` the answer is tier-first, so `cost` must not undercut the tier before it: each edit-k suggestion costs at least the largest cost among the edit-(k-1) suggestions sent, and sorting by `cost` then gives the order sent.
pub(crate) fn raise_to_tier_floor(found: &mut [Suggestion]) {
    let (mut floor, mut tier, mut tier_max) = (0u64, 0u8, 0u64);
    for s in found.iter_mut().filter(|s| s.edits > 0) {
        if s.edits != tier {
            floor = floor.max(tier_max);
            (tier, tier_max) = (s.edits, 0);
        }
        s.cost_units = s.cost_units.max(floor);
        tier_max = tier_max.max(s.cost_units);
    }
}

/// The reason an incomplete cost pool gives, if it is incomplete: cancel or the clock when generation was cut short, `work_limit` when the cap dropped edit-2 candidates.
fn pool_cut_reason(capped: bool, stopped: bool, cancelled: bool) -> Option<StopReason> {
    match (stopped, capped) {
        (true, _) if cancelled => Some(StopReason::Cancelled),
        (true, _) => Some(StopReason::Deadline),
        (false, true) => Some(StopReason::WorkLimit),
        (false, false) => None,
    }
}

fn search_language(
    session: &Session,
    sent_request: &SuggestRequest,
    bounds: &Bounds,
    screening: Screening<'_>,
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
    search.language.clone_from(&language);
    search.max_edits = max_edits;
    search.work = request.max_candidates;
    search.publish();
    let group = |mut search: Search<'_>, status: SuggestStatus| {
        // A word that needs no fix pays no scan.
        if !matches!(status, SuggestStatus::Accepted | SuggestStatus::Ignored) {
            let (vouched, scan_cut) =
                suggest_words::scan(bounds, language.as_deref(), &request.word, max_edits);
            if scan_cut {
                search.note(suggest_words::SCAN_CUT.to_string());
            }
            let max = search.max;
            search.more_after_full |= suggest_words::merge(&mut search.found, &vouched, max);
        }
        if request.cost_table.is_some() {
            raise_to_tier_floor(&mut search.found);
        }
        let stop_reason = search
            .stop
            .or(search.pool_cut)
            .or(search.more_after_full.then_some(StopReason::MaxSuggestions));
        let complete = stop_reason.is_none();
        let status = match status {
            SuggestStatus::Accepted | SuggestStatus::Ignored => status,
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
            candidates_made: search.made,
        }
    };

    // A word the grammar accepts, as `check` decides it, needs no suggestion.
    let first = bounds.within(search.remaining().max(Duration::from_millis(1)));
    let mut verdicts = Verdicts {
        session,
        bounds: &first,
        lists: bounds.lists().clone(),
        seen: HashMap::new(),
        cancelled: false,
    };
    // A person's FieldWorks mark decides as `check` does: approved needs no fix, rejected gets fixes even if it parses.
    let nfd_word: String = request.word.nfd().collect();
    let decided = super::check::judge_marked(
        bounds.marks(),
        &verdicts.lists,
        language.as_deref(),
        &mut HashSet::new(),
        &nfd_word,
        super::check::CasePolicy::WrittenThenLower,
    );
    let status = decided.as_ref().map_or_else(
        || {
            judge(
                &mut verdicts,
                &request.word,
                super::check::CasePolicy::WrittenThenLower,
            )
            .status
        },
        |judged| judged.status,
    );
    if let Some(finished) = finished_status(status) {
        let mut done = group(search, finished);
        if let Some(by) = decided.and_then(|judged| judged.by) {
            done.source = by;
        }
        return done;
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
        search.run_costed((&word, &alphabet, &seen), (costing, max_edits), &mut |_| {
            false
        });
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

/// The group status of a word a person or the source already decided: accepted and ignored words need no suggestion.
pub(super) fn finished_status(status: Status) -> Option<SuggestStatus> {
    match status {
        Status::Accepted => Some(SuggestStatus::Accepted),
        Status::Ignored => Some(SuggestStatus::Ignored),
        _ => None,
    }
}

/// Answers one `suggest` request.
pub(crate) fn run(
    session: &Session,
    request: &SuggestRequest,
    bounds: &Bounds,
) -> Result<SuggestAnswer, ErrorBody> {
    let training = session.training();
    run_with_training(session, request, bounds, training.as_deref())
}

/// `run` with the training counts it holds named: one set for the key, the search and the ranking, whatever a load or clear does meanwhile.
fn run_with_training(
    session: &Session,
    request: &SuggestRequest,
    bounds: &Bounds,
    training: Option<&crate::morpheme_stats::Training>,
) -> Result<SuggestAnswer, ErrorBody> {
    let key = stage::key_of(session, request, bounds, training.map_or(0, |t| t.id()));
    let max_cost = request.max_cost.map(CostTable::units_of);
    let ranked = |mut answer: SuggestAnswer| {
        rank::rank(&mut answer, max_cost);
        answer
    };
    // A cancelled request is answered by the search, which stops at once, never by a hit.
    if let Some(hit) = stage::lookup(session, &key).filter(|_| !bounds.is_cancelled()) {
        return Ok(ranked(SuggestAnswer {
            stage: request.first_answer_ms.map(|_| 2),
            ..(*hit).clone()
        }));
    }
    let answer = run_with(session, request, bounds, true, training)?;
    if stage::cacheable(&answer) {
        stage::keep(session, key, &answer);
    }
    Ok(ranked(answer))
}

/// `run`, with the ball screen on or off; off is the candidate-at-a-time path a test compares it with.
fn run_with(
    session: &Session,
    request: &SuggestRequest,
    bounds: &Bounds,
    use_ball: bool,
    training: Option<&crate::morpheme_stats::Training>,
) -> Result<SuggestAnswer, ErrorBody> {
    run_pooled(
        session,
        request,
        bounds,
        use_ball,
        candidates::MAX_COSTED_CANDIDATES,
        training,
    )
}

/// `run_with`, with the cost pool's edit-2 cap named.
fn run_pooled(
    session: &Session,
    request: &SuggestRequest,
    bounds: &Bounds,
    use_ball: bool,
    pool_cap: usize,
    training: Option<&crate::morpheme_stats::Training>,
) -> Result<SuggestAnswer, ErrorBody> {
    let started = Instant::now();
    let timeout = Duration::from_millis(request.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS));
    let order: Vec<Option<&str>> = match &request.languages {
        None => vec![None],
        Some(set) => set.iter().map(|tag| Some(tag.as_str())).collect(),
    };
    let stage = stage::Stage::of(request, bounds, request.word.nfc().collect());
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
    .then(|| screen_state(session));
    let costing = match &request.cost_table {
        Some(wire) => {
            let table = wire
                .compiled()
                .map_err(|message| ErrorBody::new(ErrorCode::BadRequest, message))?;
            Some(Costing {
                table,
                max_cost: request.max_cost.map(CostTable::units_of),
                pool_cap,
            })
        }
        None => None,
    };
    if let Some(stage) = &stage {
        stage.set_screen(screen);
    }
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
            candidates_made: 0,
        });
    }
    for (language, source) in held {
        let group = match source {
            SpellingSource::Grammar => search_language(
                session,
                request,
                bounds,
                Screening {
                    state: screen.unwrap_or(ScreenState::Absent),
                    ball: use_ball,
                    stage: stage.as_ref(),
                    training,
                },
                (started, timeout),
                language,
                costing.as_ref(),
            ),
            SpellingSource::Dictionary(pack) => suggest_dictionary::search_dictionary(
                pack,
                request,
                bounds,
                started,
                timeout,
                language.expect("a dictionary has a language"),
            )?,
        };
        if let Some(stage) = &stage {
            stage.finished(&group);
        }
        results.push(group);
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
        stage: request.first_answer_ms.map(|_| 2),
    })
}

#[path = "suggest_stage.rs"]
pub(crate) mod stage;

#[path = "suggest_rank.rs"]
mod rank;

#[cfg(test)]
#[path = "suggest_cost_order_tests.rs"]
mod cost_order_tests;

#[cfg(all(test, feature = "screen"))]
#[path = "suggest_ball_tests.rs"]
mod ball_tests;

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
                marks: None,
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
        use pg_cascade::Interrupt;
        use pg_parse::EngineConfig;
        use serde_json::{json, Value};

        use super::super::ball_tests::{request, without_ball_notes};
        use super::super::ScreenState;
        use crate::screen::{Verdict, Word};
        use crate::{CallCtx, CancelToken, Request, Session};

        /// One root, `kat`, over the letters a, t and k; the grammar itself does not guess.
        const GRAMMAR: &str = include_str!("../../tests/data/screen-guess-roots-grammar.xml");

        fn guessing(config: EngineConfig) -> Session {
            let session = Session::open_hc_xml(GRAMMAR, config.with_guess(Some(true))).unwrap();
            // A suggest never waits for the build, so a test that wants the screen builds it first.
            session.screen(&pg_cascade::Interrupt::never()).unwrap();
            session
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
                    marks: None,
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
                        marks: None,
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
            session.screen(&Interrupt::never()).unwrap();
            let answer = ask(&session, json!({"word": "kt", "maxEdits": 2}));
            assert_eq!(answer["screen"], "used", "{answer}");
            assert_eq!(answer["maxEditsApplied"], 2, "{answer}");
            assert_eq!(answer["results"][0]["suggestions"][0]["word"], "kat");
        }

        #[test]
        fn a_supplied_root_stands_the_screen_down_on_a_guessing_session_too() {
            let session = guessing(EngineConfig::cli());
            session.screen(&Interrupt::never()).unwrap();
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
            assert_eq!(answer["screen"], "rootsSupplied", "{answer}");
            assert_eq!(answer["maxEditsApplied"], 1, "{answer}");
            assert_eq!(
                answer["results"][0]["suggestions"][0]["word"], "tak",
                "{answer}"
            );
        }

        /// A session as `serve` has it: the screen's warm-up started, not finished.
        fn cold() -> Session {
            cold_with(|_| {})
        }

        /// As [`cold`], with `arm` run on the session before the build starts, so a fast machine cannot finish it first.
        fn cold_with(arm: impl FnOnce(&Session)) -> Session {
            let session =
                Session::open_hc_xml(GRAMMAR, EngineConfig::cli().with_guess(Some(true))).unwrap();
            arm(&session);
            session.prebuild_screen();
            session
        }

        #[test]
        fn a_host_without_a_warm_up_builds_on_first_use_and_never_says_building() {
            let session =
                Session::open_hc_xml(GRAMMAR, EngineConfig::cli().with_guess(Some(true))).unwrap();
            let answer = ask(&session, json!({"word": "kt", "maxEdits": 2}));
            assert_eq!(answer["screen"], "used", "{answer}");
            assert_eq!(answer["maxEditsApplied"], 2, "{answer}");
        }

        #[test]
        fn a_suggest_during_the_build_says_building_and_caps_edits_at_one() {
            let session = cold_with(|s| s.screen_builds().probe.hold_build(true));
            let answer = ask(&session, json!({"word": "kt", "maxEdits": 2}));
            assert_eq!(answer["screen"], "building", "{answer}");
            assert_eq!(answer["maxEditsApplied"], 1, "{answer}");
            session.screen_builds().probe.hold_build(false);
            session.screen(&Interrupt::never()).unwrap();
            let answer = ask(&session, json!({"word": "kt", "maxEdits": 2}));
            assert_eq!(answer["screen"], "used", "{answer}");
        }

        #[test]
        fn a_build_that_panicked_is_reported_failed_on_every_suggest() {
            let session = cold_with(|s| {
                s.screen_builds()
                    .probe
                    .panic_build
                    .store(true, std::sync::atomic::Ordering::SeqCst);
            });
            let first = ask(&session, json!({"word": "kt", "maxEdits": 2}));
            // the build thread may still be starting; a later ask finds its failure kept
            assert!(
                ["building", "failed"].contains(&first["screen"].as_str().unwrap()),
                "{first}"
            );
            assert!(session.screen(&Interrupt::never()).is_err());
            for _ in 0..2 {
                let answer = ask(&session, json!({"word": "kt", "maxEdits": 2}));
                assert_eq!(answer["screen"], "failed", "{answer}");
                assert_eq!(answer["maxEditsApplied"], 1, "{answer}");
            }
        }

        #[test]
        fn a_suggest_never_waits_for_the_build_and_the_next_finds_the_screen() {
            let session = cold();
            let first = ask(&session, json!({"word": "kt", "maxEdits": 2}));
            assert!(
                ["building", "used"].contains(&first["screen"].as_str().unwrap()),
                "{first}"
            );
            session.screen(&Interrupt::never()).unwrap();
            let answer = ask(&session, json!({"word": "kt", "maxEdits": 2}));
            assert_eq!(answer["screen"], "used", "{answer}");
            assert_eq!(answer["maxEditsApplied"], 2, "{answer}");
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
                let ball = super::super::run_with(&session, &req, &bounds, true, None).unwrap();
                let each = super::super::run_with(&session, &req, &bounds, false, None).unwrap();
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
                    stage: None,
                    training: None,
                },
                web_time::Instant::now(),
                timeout,
                10,
            )
        }

        fn alphabet(session: &Session) -> crate::candidates::Alphabet {
            super::super::alphabet_of(session).into_owned()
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
                source: None,
                cost_units: 0,
                penalty_units: 0,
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
