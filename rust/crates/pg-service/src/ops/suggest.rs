//! `suggest`: spelling suggestions for one word, each one verified by the grammar. Wire shape and the search rules:
//! `docs/formats/serve-protocol.md`, "Op `suggest`". The candidates are made by `crate::candidates`; the verdict on
//! each is [`Session::check_word_bounded`] (so its verdict cache), and, on a build with `screen`, a candidate the
//! screen proves unparsable is skipped without a parse. This module owns the request, the language order, the
//! total deadline and what the answer says about how far the search got.

use std::collections::HashSet;
use std::iter::Peekable;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;
use web_time::{Duration, Instant};

use super::check::{judge, validate_languages, Verdicts};
use super::suggest_screen::screen_state_of;
use super::{suggest_dictionary, suggest_words};
use crate::bounds::Bounds;
use crate::candidates::{self, Alphabet, Candidate, Kind, Tier2};
use crate::cost_table::{self, CostTable, CostTableWire};
use crate::envelope::{ErrorBody, ErrorCode, OpRequest};
use crate::morpheme_stats::{CoverageState, LiveShape};
use crate::session::{Session, SpellingSource};
use crate::suggest_weights::{SuggestWeights, Weights};
use crate::verdict::Status;
use crate::{ScriptChange, Source, StopReason};

const VERSION: u32 = 1;
const REQUEST_FIELDS: [&str; 12] = [
    "word",
    "languages",
    "maxSuggestions",
    "maxEdits",
    "timeoutMs",
    "costTable",
    "maxCost",
    "firstAnswerMs",
    "maxCandidates",
    "suggestWeights",
    "suggestWeightsPath",
    "documentId",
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
    /// A `pangloss.costTable/1` document (`docs/formats/cost-table.md`). With it, a grammar group's edit candidates are tried edit-1 first and then edit-2, cheapest first inside each; the default weights add 101 to an edit-2 score, so the table never lifts an edit-2 word above an edit-1 word. A dictionary group ignores it. Absent means every edit costs 1.0. Every suggestion carries `cost` either way.
    #[serde(default)]
    pub cost_table: Option<Box<CostTableWire>>,
    /// The most total cost an edit candidate may have, 0 to 200; candidates over it are never made. Needs `costTable`. `maxEdits` still counts raw edits.
    #[serde(default)]
    pub max_cost: Option<f64>,
    /// Ask for a first answer: after this many milliseconds, if the search is still running, a `partial` frame carries the suggestions found so far (at most `maxSuggestions` per language), `stage` 1, and the final `result` (`stage` 2) follows for the same `id`. Replace the partial's list with the final one, never append: with a `costTable` the final may re-cost, reorder and drop edit-1 suggestions the partial showed; without one each partial list is a prefix of the final. 1 to 9999 and less than `timeoutMs`. Absent means one response. `ready.suggestStaging` says what PanGloss recommends.
    #[serde(default)]
    pub first_answer_ms: Option<u64>,
    /// A work bound that does not depend on the clock: the search stops with `work_limit` once it has tried this many candidates, and a `costTable` search stops making edit-2 candidates once it has made this many unique edit candidates. 1 to 1000000000; absent is no bound. The deterministic counterpart of `timeoutMs`: the same request gives the same answer on every run, which the clock cannot promise. `maxWork` is not this bound; it bounds each candidate's verification.
    #[serde(default)]
    pub max_candidates: Option<u64>,
    /// A whole `pangloss-suggest-weights/v1` file inline, as TOML text (`docs/formats/suggest-weights.md`): every number that orders the answer. It ranks every language of the request. Absent means the shipped file for each group's language, the built-in default for a language with none. Not with `suggestWeightsPath`.
    #[serde(default)]
    pub suggest_weights: Option<String>,
    /// A file holding the same weights as UTF-8 TOML, a regular file of at most 16 MiB, read when the request runs. Not with `suggestWeights`.
    #[serde(default)]
    pub suggest_weights_path: Option<String>,
    /// Optional open `documentStats` document id whose live word-shape counts blend with static training when `frequency.document_weight > 0`, and whose coverage state is reported in `documentCoverage`.
    #[serde(default)]
    pub document_id: Option<String>,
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
        match (&self.suggest_weights, &self.suggest_weights_path) {
            (Some(_), Some(_)) => {
                return Err("send at most one of \"suggestWeights\" (the weights inline) and \"suggestWeightsPath\" (a file holding them)".to_string())
            }
            (None, Some(path)) if path.is_empty() => {
                return Err("\"suggestWeightsPath\" must not be empty".to_string())
            }
            _ => {}
        }
        if let Some(doc_id) = &self.document_id {
            super::document_stats::validate_document_id(doc_id)?;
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
    /// The suggestion's score, always present; lower is better, and sorting by `cost` gives the order sent. It is the weights' offset for its edit count, the total of its edits' costs (a `costTable`'s, or 1.0 per edit without one), the weights' variant cost, and what morpheme counts add (`docs/formats/suggest-weights.md`). With the default weights a case or diacritic variant costs 0, a one-edit suggestion its edits' costs, a two-edit suggestion 101 more, and a person's own word its offset alone. For a dictionary group `cost` is not a sort key: the pack's order stands.
    #[serde(rename = "cost", serialize_with = "serialize_cost")]
    #[cfg_attr(feature = "schema", schemars(with = "f64"))]
    pub cost_units: u64,
    /// What the training/document counts the search held add to `cost_units` when a reply is ranked; 0 with none. Never sent.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub(crate) penalty_units: u64,
    /// Unpenalized base score in `UNIT`s (before frequency counts). Never sent.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub(crate) base_cost_units: u64,
    /// Pre-sort search order index for restoring tie-break order on cache re-ranking. Never sent.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub(crate) search_index: u32,
    /// Whether this suggestion was verified by the grammar (subject to count penalty), vs vouched-only. Never sent.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub(crate) from_grammar: bool,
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

/// Which `pangloss-suggest-weights/v1` file ranked a `suggest` group: its `language` tag (`"default"` for the built-in default) and the lowercase hex SHA-256 of its raw TOML bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SuggestWeightsUsed {
    /// The `language` key of the weights file used (for example `"default"`, a shipped per-language tag, or a custom file's tag).
    pub language: String,
    /// Lowercase hex SHA-256 of the raw TOML bytes of the weights file used.
    pub sha: String,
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
    /// A grammar's, by `cost`; a tie keeps the search's order, which is by kind and edits, then word with a `costTable` or generation order without one. A dictionary's: the pack's order with candidates containing whitespace after every single-word candidate.
    pub suggestions: Vec<Suggestion>,
    /// True when every candidate the request allowed was tried.
    pub complete: bool,
    /// Why the search stopped early: `deadline`, `cancelled`, `max_suggestions`, or `work_limit` (the request's `maxCandidates` candidates were tried or made, or a `costTable` request's candidate pool reached its cap, `cost_candidates_capped`). A pool whose generation ran out of time (`cost_generation_stopped`) says `deadline`, or `cancelled` after a cancel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
    /// What cut a candidate verification or the candidate list short: `capped`, `capture_capped`, `timed_out`, `diacritic_variants_capped`, `cost_candidates_capped` (the candidate pool of a `costTable` request reached its cap) and `cost_generation_stopped` (edit-2 generation ran out of the time left once edit-1 was verified, was cancelled, or made `maxCandidates` unique edit candidates); and why an edit tier fell back to screening candidate by candidate: `ball_capped` (a screen cap), `ball_off_alphabet` (the word, or at two edits an alphabet letter, has no tape symbol), `ball_stopped` (the edit-1 ball overran its share of the time) or `ball_undecided`.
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
    /// Which `pangloss-suggest-weights/v1` file ranked this group (`language` tag and lowercase hex SHA-256 of its raw TOML bytes).
    pub weights: SuggestWeightsUsed,
    /// Per-group screen state, emitted when the session holds multiple grammars (`N > 1`). Omitted when `N == 1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<ScreenState>,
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
    /// Coverage state (`"complete"` or `"partial"`) of the `documentId` requested, absent when `documentId` was omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_coverage: Option<CoverageState>,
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
        "reasons": ["document_unknown"],
        "documentCoverage": ["complete", "partial"],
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
        "suggestWeights": {
            "format": crate::suggest_weights::FORMAT,
            "inputs": ["suggestWeights", "suggestWeightsPath"],
            "appliesTo": ["grammar"],
        },
        "defaults": {"maxSuggestions": DEFAULT_SUGGESTIONS, "maxEdits": MAX_EDITS, "timeoutMs": DEFAULT_TIMEOUT_MS},
        "screenPrefilter": cfg!(feature = "screen"),
    })
}

/// The letters edits draw from for `slot_idx`.
pub(crate) fn alphabet_of_slot(
    session: &Session,
    slot_idx: usize,
) -> std::borrow::Cow<'_, Alphabet> {
    #[cfg(not(test))]
    return std::borrow::Cow::Borrowed(session.alphabet_of(slot_idx));
    #[cfg(test)]
    {
        let extra = tests::EXTRA_LETTERS.with(|letters| letters.borrow().clone());
        let mut entries = crate::script::entries_of(session, slot_idx);
        entries.extend(extra.iter().map(String::as_str));
        std::borrow::Cow::Owned(Alphabet::with_attested(
            entries,
            crate::script::lexicon_forms_of(session, slot_idx),
        ))
    }
}

#[cfg(test)]
pub(crate) fn alphabet_of(session: &Session) -> std::borrow::Cow<'_, Alphabet> {
    alphabet_of_slot(session, 0)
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
    ranker: Option<&'a rank::CountRanker<'a>>,
    /// The weights that rank this language's group.
    weights: &'a SuggestWeights,
    /// The cheapest single edit of the table or prices this search uses, in `UNIT`s.
    min_edit: u64,
    /// The request's `maxCost` in `UNIT`s: counts never lift a score past what a suggestion of that cost has.
    max_cost: Option<u64>,
}

/// One language's search.
struct Search<'a> {
    session: &'a Session,
    slot_idx: usize,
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
    ranker: Option<&'a rank::CountRanker<'a>>,
    weights: &'a SuggestWeights,
    /// `weights` order the search's stages (swap, variants, edit-1, edit-2) strictly, so reaching `max` ends the search; otherwise a later stage may still rank among the first `max` and the search runs on.
    ordered: bool,
    /// What a candidate of each stage (variants, edit-1, edit-2) scores at least, before counts.
    floors: [u64; 3],
    /// The first stage whose candidates the search has not finished.
    stage_now: usize,
    max_cost: Option<u64>,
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
        slot_idx: usize,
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
            slot_idx,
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
            ranker: screening.ranker,
            weights: screening.weights,
            ordered: screening.ranker.is_none()
                && screening.weights.stages_are_ordered(screening.min_edit),
            floors: screening.weights.stage_floors(screening.min_edit),
            stage_now: 0,
            max_cost: screening.max_cost,
            penalty: 0,
            max_edits: 0,
            #[cfg(feature = "screen")]
            use_ball: screening.ball,
            #[cfg(feature = "screen")]
            ball: None,
        }
    }

    /// The score of a suggestion this search makes, before counts: `raw` is the sum of its edits' costs.
    pub(super) fn score(&self, kind: SuggestionKind, edits: u8, raw: u64) -> u64 {
        self.weights.score(kind, edits, raw, !self.swaps.is_empty())
    }

    /// The score of a suggestion with its counts: the penalty is added, never past the score a `maxCost` suggestion of its kind and edit count has, and never to a script swap.
    fn scored(&self, kind: SuggestionKind, edits: u8, raw: u64, penalty: u64) -> u64 {
        let base = self.score(kind, edits, raw);
        self.weights.clamp_penalty(
            base,
            kind,
            edits,
            self.max_cost,
            !self.swaps.is_empty(),
            penalty,
        )
    }

    /// Whether the search may stop with `max` suggestions held: with no counts, when the stages are strictly ordered; with counts, when no unseen candidate can score below the `max`-th best held score, an unseen word having a penalty of at least 0.
    fn may_stop(&self, from_stage: usize) -> bool {
        #[cfg(test)]
        if crate::suggest_weights::tests::NO_EARLY_STOP.with(std::cell::Cell::get) {
            return false;
        }
        if self.found.len() < self.max {
            return false;
        }
        if self.ranker.is_none() {
            return self.ordered;
        }
        let mut scores: Vec<u64> = self.found.iter().map(|s| s.cost_units).collect();
        scores.sort_unstable();
        let worst = scores[self.max - 1];
        self.floors[from_stage..]
            .iter()
            .all(|&floor| floor >= worst)
    }

    /// Between tiers: with counts held, whether `max` suggestions are in hand that no candidate of `stage` or later can beat. `more` is whether such candidates exist.
    fn done_before(&mut self, stage: usize, more: bool) -> bool {
        self.stage_now = stage;
        if self.ranker.is_some() && self.may_stop(stage) {
            self.more_after_full |= more;
            return true;
        }
        false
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
        let Ok(screen) = self
            .session
            .screen_of(self.slot_idx, &pg_cascade::Interrupt::never())
        else {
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
        let Ok(screen) = self
            .session
            .screen_of(self.slot_idx, &pg_cascade::Interrupt::never())
        else {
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
        let Ok(screen) = self
            .session
            .screen_of(self.slot_idx, &pg_cascade::Interrupt::never())
        else {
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
        let verdict = self
            .session
            .check_word_bounded_of(self.slot_idx, &candidate.word, &bounds);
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
        if let (Some(ranker), Status::Accepted) = (self.ranker, verdict.status) {
            self.penalty = ranker.penalty_of(&verdict, &self.weights.frequency);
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
            let base = self.score(SuggestionKind::Script, 0, 0);
            self.found.push(Suggestion {
                word: mapped.nfc().collect(),
                kind: SuggestionKind::Script,
                edits: 0,
                changes: self.swaps.clone(),
                source: None,
                cost_units: base,
                base_cost_units: base,
                penalty_units: std::mem::take(&mut self.penalty),
                search_index: 0,
                from_grammar: true,
            });
            if self.may_stop(0) {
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
                let kind = match candidate.kind {
                    Kind::Case => SuggestionKind::Case,
                    Kind::Diacritic => SuggestionKind::Diacritic,
                    Kind::Edit => SuggestionKind::Edit,
                };
                let base = self.score(kind, candidate.edits, candidate.cost);
                self.found.push(Suggestion {
                    word: candidate.word.nfc().collect(),
                    kind,
                    edits: candidate.edits,
                    changes: self.swaps.clone(),
                    source: None,
                    cost_units: self.scored(kind, candidate.edits, candidate.cost, self.penalty),
                    base_cost_units: base,
                    penalty_units: std::mem::take(&mut self.penalty),
                    search_index: 0,
                    from_grammar: true,
                });
                self.publish();
                if self.may_stop(self.stage_now) {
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
    (session, slot_idx): (&Session, usize),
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
    let mut search = Search::new(session, slot_idx, bounds, screening, started, timeout, max);
    search.language.clone_from(&language);
    search.max_edits = max_edits;
    search.work = request.max_candidates;
    search.publish();
    let group = |mut search: Search<'_>, status: SuggestStatus| {
        // A word that needs no fix pays no scan.
        if !matches!(status, SuggestStatus::Accepted | SuggestStatus::Ignored) {
            let (vouched, scan_cut) = suggest_words::scan(
                bounds,
                language.as_deref(),
                &request.word,
                max_edits,
                search.weights,
            );
            if scan_cut {
                search.note(suggest_words::SCAN_CUT.to_string());
            }
            suggest_words::merge(&mut search.found, &vouched);
        }
        for (idx, suggestion) in search.found.iter_mut().enumerate() {
            suggestion.search_index = idx as u32;
        }
        // `cost` is the score, so the answer is in `cost` order; a tie keeps the search's order, which is the old tier order.
        search.found.sort_by_key(|s| s.cost_units);
        if search.found.len() > search.max {
            search.found.truncate(search.max);
            search.more_after_full = true;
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
            weights: search.weights.used(),
            screen: session.is_multi_grammar().then_some(search.screen),
        }
    };

    // A word the grammar accepts, as `check` decides it, needs no suggestion.
    let first = bounds.within(search.remaining().max(Duration::from_millis(1)));
    let mut verdicts = Verdicts::new(session, &first);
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
                slot_idx,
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
    let analysis = session.script_inventory_of(slot_idx).analyse(sent);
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
    let alphabet = alphabet_of_slot(session, slot_idx);
    let (tier0, capped) = candidates::tier0(&word, &alphabet);
    if capped {
        search.note("diacritic_variants_capped".to_string());
    }
    let mut seen: HashSet<String> = tier0.iter().map(|c| c.word.clone()).collect();
    seen.insert(word.nfd().collect());
    if !search.run_tier(tier0.into_iter(), max_edits >= 1)
        || max_edits == 0
        || search.done_before(1, true)
    {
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
    if !search.run_tier(edit1.iter().cloned().map(as_edit(1)), max_edits >= 2)
        || max_edits == 1
        || search.done_before(2, true)
    {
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
    run_with_training(session, request, bounds, session.training().as_deref())
}

/// The weights `request` names: its inline file, its file, or the shipped ones.
fn weights_of(request: &SuggestRequest) -> Result<Weights, ErrorBody> {
    let text = match (&request.suggest_weights, &request.suggest_weights_path) {
        (Some(text), _) => text.clone(),
        (None, Some(path)) => super::word_lists::read_text("suggest weights", path)?,
        (None, None) => return Ok(Weights::Shipped),
    };
    Ok(Weights::Host(std::sync::Arc::new(
        SuggestWeights::from_text(&text)?,
    )))
}

/// Re-applies frequency ranking (training + optional live document) to a cached unranked answer.
fn rerank_cached_answer(
    session: &Session,
    answer: &mut SuggestAnswer,
    bounds: &Bounds,
    doc_owner: Option<usize>,
    doc: Option<&LiveShape>,
    weights: &Weights,
    max_cost: Option<u64>,
) {
    for group in &mut answer.results {
        let own = weights.for_language(group.language.as_deref());
        group.weights = own.used();
        if group.source != Source::Grammar || group.status != SuggestStatus::Suggestions {
            continue;
        }
        let slot_idx = group
            .language
            .as_deref()
            .and_then(|tag| match session.spelling_source(tag) {
                Some((_, SpellingSource::Grammar(idx))) => Some(idx),
                _ => None,
            })
            .unwrap_or(0);
        let training = session.training_of(slot_idx);
        let active_doc = doc.filter(|_| own.uses_document() && doc_owner == Some(slot_idx));
        if own.counts_weigh() {
            if let Some(ranker) =
                rank::CountRanker::new_for_slot(session, slot_idx, training.as_deref(), active_doc)
            {
                for suggestion in &mut group.suggestions {
                    if suggestion.from_grammar && suggestion.kind != SuggestionKind::Script {
                        let nfd: String = suggestion.word.nfd().collect();
                        let verdict = session.check_word_bounded_of(slot_idx, &nfd, bounds);
                        let penalty = if verdict.status == Status::Accepted {
                            ranker.penalty_of(&verdict, &own.frequency)
                        } else {
                            0
                        };
                        suggestion.penalty_units = penalty;
                        suggestion.cost_units = own.clamp_penalty(
                            suggestion.base_cost_units,
                            suggestion.kind,
                            suggestion.edits,
                            max_cost,
                            !suggestion.changes.is_empty(),
                            penalty,
                        );
                    }
                }
            }
        }
        group.suggestions.sort_by_key(|s| s.cost_units);
    }
}

/// `run` with the training counts it holds named: one set for the key, the search and the ranking, whatever a load or clear does meanwhile.
fn run_with_training(
    session: &Session,
    request: &SuggestRequest,
    bounds: &Bounds,
    training: Option<&crate::morpheme_stats::Training>,
) -> Result<SuggestAnswer, ErrorBody> {
    if session.is_multi_grammar() && request.languages.is_none() {
        return Err(ErrorBody::new(
            ErrorCode::BadRequest,
            "this session holds multiple grammars; \"languages\" is required",
        )
        .with_field("reason", "languages_required"));
    }
    let weights = weights_of(request)?;
    let (doc_owner, doc_coverage, doc_shape) = match &request.document_id {
        Some(doc_id) => {
            let (owner, cov, shape) = {
                let mut docs = session
                    .documents()
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                docs.rank_snapshot(doc_id, session, weights.any_uses_document())
                    .map_err(|e| super::document_stats::rank_document_error("suggest", e))?
            };
            (Some(owner), Some(cov), shape)
        }
        None => (None, None, None),
    };
    let slot_revisions: Vec<(usize, pg_lexicon::Revision)> = (0..session.grammar_count())
        .map(|i| (i, session.lexicon_revision_of(i)))
        .collect();
    let training_key = if session.is_multi_grammar() {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        for i in 0..session.grammar_count() {
            session.training_of(i).map_or(0, |t| t.id()).hash(&mut h);
        }
        h.finish()
    } else {
        training.map_or(0, |t| t.id())
    };
    let key = stage::key_of(
        session,
        request,
        bounds,
        training_key,
        slot_revisions,
        &weights,
    );
    // A cancelled request is answered by the search, which stops at once, never by a hit.
    if let Some(hit) = stage::lookup(session, &key).filter(|_| !bounds.is_cancelled()) {
        let mut answer = SuggestAnswer {
            stage: request.first_answer_ms.map(|_| 2),
            document_coverage: doc_coverage,
            ..(*hit).clone()
        };
        rerank_cached_answer(
            session,
            &mut answer,
            bounds,
            doc_owner,
            doc_shape.as_ref(),
            &weights,
            request.max_cost.map(CostTable::units_of),
        );
        return Ok(answer);
    }
    let answer = run_pooled_with_doc(
        session,
        request,
        bounds,
        true,
        candidates::MAX_COSTED_CANDIDATES,
        (
            training,
            doc_owner,
            doc_shape.as_ref(),
            doc_coverage,
            &weights,
        ),
    )?;
    if stage::cacheable(&answer) {
        stage::keep(session, key, &answer);
    }
    Ok(answer)
}

/// `run`, with the ball screen on or off; off is the candidate-at-a-time path a test compares it with.
#[cfg(all(test, feature = "screen"))]
fn run_with(
    session: &Session,
    request: &SuggestRequest,
    bounds: &Bounds,
    use_ball: bool,
    training: Option<&crate::morpheme_stats::Training>,
    weights: &Weights,
) -> Result<SuggestAnswer, ErrorBody> {
    run_pooled(
        session,
        request,
        bounds,
        use_ball,
        candidates::MAX_COSTED_CANDIDATES,
        (training, weights),
    )
}

/// `run_with`, with the cost pool's edit-2 cap named.
#[cfg(all(test, feature = "screen"))]
fn run_pooled(
    session: &Session,
    request: &SuggestRequest,
    bounds: &Bounds,
    use_ball: bool,
    pool_cap: usize,
    (training, weights): (Option<&crate::morpheme_stats::Training>, &Weights),
) -> Result<SuggestAnswer, ErrorBody> {
    run_pooled_with_doc(
        session,
        request,
        bounds,
        use_ball,
        pool_cap,
        (training, None, None, None, weights),
    )
}

fn run_pooled_with_doc(
    session: &Session,
    request: &SuggestRequest,
    bounds: &Bounds,
    use_ball: bool,
    pool_cap: usize,
    (training, doc_owner, doc_shape, document_coverage, weights): (
        Option<&crate::morpheme_stats::Training>,
        Option<usize>,
        Option<&LiveShape>,
        Option<CoverageState>,
        &Weights,
    ),
) -> Result<SuggestAnswer, ErrorBody> {
    let started = Instant::now();
    let timeout = Duration::from_millis(request.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS));
    let order: Vec<Option<&str>> = match &request.languages {
        None => vec![None],
        Some(set) => set.iter().map(|tag| Some(tag.as_str())).collect(),
    };
    let stage = stage::Stage::of(
        request,
        bounds,
        request.word.nfc().collect(),
        document_coverage,
    );
    let mut held: Vec<(Option<String>, SpellingSource<'_>)> = Vec::new();
    for tag in order {
        let entry = match tag {
            None => Some((
                session.check_language().map(str::to_string),
                SpellingSource::Grammar(0),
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
    let first_grammar_slot = held.iter().find_map(|(_, source)| match source {
        SpellingSource::Grammar(idx) => Some(*idx),
        SpellingSource::Dictionary(_) => None,
    });
    let screen = if held.is_empty() {
        Some(screen_state_of(session, 0))
    } else {
        first_grammar_slot.map(|idx| screen_state_of(session, idx))
    };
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
        let language = request.languages.as_ref().and_then(|s| s.first().cloned());
        let own = weights.for_language(language.as_deref());
        results.push(SuggestGroup {
            language,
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
            weights: own.used(),
            screen: None,
        });
    }
    for (language, source) in held {
        let own: &SuggestWeights = weights.for_language(language.as_deref());
        // Weights that price edits other than 1.0 give a request with no costTable the table of those prices.
        let flat = (costing.is_none() && !own.edits_are_flat()).then(|| Costing {
            table: std::sync::Arc::new(CostTable::flat(own.edit)),
            max_cost: None,
            pool_cap,
        });
        let group = match source {
            SpellingSource::Grammar(slot_idx) => {
                let slot_screen = if Some(slot_idx) == first_grammar_slot {
                    screen.unwrap_or(ScreenState::Absent)
                } else {
                    screen_state_of(session, slot_idx)
                };
                let held_training = if slot_idx == 0 {
                    None
                } else {
                    session.training_of(slot_idx)
                };
                let slot_training = if slot_idx == 0 {
                    training
                } else {
                    held_training.as_deref()
                };
                let active_doc =
                    doc_shape.filter(|_| own.uses_document() && doc_owner == Some(slot_idx));
                let ranker = own
                    .counts_weigh()
                    .then(|| {
                        rank::CountRanker::new_for_slot(
                            session,
                            slot_idx,
                            slot_training,
                            active_doc,
                        )
                    })
                    .flatten();
                search_language(
                    (session, slot_idx),
                    request,
                    bounds,
                    Screening {
                        state: slot_screen,
                        ball: use_ball,
                        stage: stage.as_ref(),
                        ranker: ranker.as_ref(),
                        weights: own,
                        min_edit: costing
                            .as_ref()
                            .or(flat.as_ref())
                            .map_or_else(|| own.cheapest_flat_edit(), |c| c.table.cheapest_edit()),
                        max_cost: request.max_cost.map(CostTable::units_of),
                    },
                    (started, timeout),
                    language,
                    costing.as_ref().or(flat.as_ref()),
                )
            }
            SpellingSource::Dictionary(pack) => suggest_dictionary::search_dictionary(
                pack,
                request,
                bounds,
                started,
                timeout,
                language.expect("a dictionary has a language"),
                own,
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
        document_coverage,
        max_edits_applied: applied,
        results,
        stage: request.first_answer_ms.map(|_| 2),
    })
}

#[path = "suggest_stage.rs"]
pub(crate) mod stage;

#[path = "suggest_rank.rs"]
mod rank;

#[cfg(all(test, feature = "screen"))]
#[path = "suggest_stop_property_tests.rs"]
mod stop_property_tests;

#[cfg(test)]
#[path = "suggest_cost_order_tests.rs"]
mod cost_order_tests;

#[cfg(all(test, feature = "screen"))]
#[path = "suggest_ball_tests.rs"]
mod ball_tests;

#[cfg(test)]
#[path = "suggest_tests.rs"]
mod tests;
