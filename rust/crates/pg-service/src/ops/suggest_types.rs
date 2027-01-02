//! Request, answer, and capability metadata types for `suggest`.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use super::check::validate_languages;
use super::suggest_screen::ScreenState;
use crate::bounds::Bounds;
use crate::candidates;
use crate::cost_table::{self, CostTableWire};
use crate::envelope::{AnswerBody, ErrorBody, OpRequest};
use crate::morpheme_stats::CoverageState;
use crate::ops::ServiceOp;
use crate::session::Session;
use crate::{ScriptChange, Source, StopReason};

const VERSION: u32 = 1;

impl ServiceOp for SuggestRequest {
    const NAME: &'static str = "suggest";
    const PANIC_MESSAGE: &'static str = "suggester panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &[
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
        "includeAnalyses",
        "lmUnitsPerNat",
        "lmAffixWeight",
        "lmBayesLiftAlpha",
        "lmEntropyGateStrength",
        "lmTemperature",
        "contextLeft",
        "contextRight",
    ];
    const ERROR_CODES: &'static [&'static str] = &["bad_request", "internal"];

    fn describe() -> Option<Value> {
        Some(describe())
    }

    fn dispatch(
        self,
        session: &Session,
        bounds: &Bounds,
    ) -> Result<(usize, AnswerBody), ErrorBody> {
        super::suggest::run(session, &self, bounds).map(|body| (0, AnswerBody::Suggest(body)))
    }
}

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
/// Most edits a search makes without the screen.
const MAX_EDITS_WITHOUT_SCREEN: u64 = 1;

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
    /// Total wall clock for the whole request in milliseconds, 0 to 10000; 0 disables the wall-clock deadline (bounded by `maxCandidates` and `maxEdits`); absent is 1000.
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    /// A `pangloss.costTable/1` document (`docs/formats/cost-table.md`). With it, a grammar group's edit candidates are tried edit-1 first and then edit-2, cheapest first inside each; the default weights add 101 to an edit-2 score, so the table never lifts an edit-2 word above an edit-1 word. A dictionary group ignores it. Absent means every edit costs 1.0. Every suggestion carries `cost` either way.
    #[serde(default)]
    pub cost_table: Option<Box<CostTableWire>>,
    /// The most total cost an edit candidate may have, 0 to 200; candidates over it are never made. Needs `costTable`. `maxEdits` still counts raw edits.
    #[serde(default)]
    pub max_cost: Option<f64>,
    /// Ask for a first answer: after this many milliseconds, if the search is still running, a `partial` frame carries the suggestions found so far (at most `maxSuggestions` per language), `stage` 1, and the final `result` (`stage` 2) follows for the same `id`. Replace the partial's list with the final one, never append: with a `costTable` the final may re-cost, reorder and drop edit-1 suggestions the partial showed; without one each partial list is a prefix of the final. 1 to 9999 (and less than `timeoutMs` when `timeoutMs` is positive). Absent means one response. `ready.suggestStaging` says what PanGloss recommends.
    #[serde(default)]
    pub first_answer_ms: Option<u64>,
    /// A work bound that does not depend on the clock: the search stops with `work_limit` once it has verified (or tried in tier 0) this many candidates (screened-out misses do not charge it), and a fallback `costTable` search stops making edit-2 candidates once it has made this many unique edit candidates. 1 to 1000000000; absent is no bound. The deterministic counterpart of `timeoutMs`: the same request gives the same answer on every run, which the clock cannot promise. `maxWork` is not this bound; it bounds each candidate's verification.
    #[serde(default)]
    pub max_candidates: Option<u64>,
    /// A whole `pangloss-suggest-weights/v1` file inline, as TOML text (`docs/formats/suggest-weights.md`): every number that orders the answer. It ranks every language of the request. Absent means the shipped file for each group's language, the built-in default for a language with none. Not with `suggestWeightsPath`.
    #[serde(default)]
    pub suggest_weights: Option<String>,
    /// A file holding the same weights as UTF-8 TOML, a regular file of at most 16 MiB, read when the request runs. Not with `suggestWeights`.
    #[serde(default)]
    pub suggest_weights_path: Option<String>,
    /// Optional open `documentStats` document id whose live counts participate when `frequency.units_per_nat > 0 && frequency.document_weight > 0` (word-shape blending), `frequency.doc_word_weight > 0` (surface-word bonus), or `frequency.doc_recency_weight > 0` (IDF-gated recency with non-empty `TRNG` v2 `wordCounts`), and whose coverage state is reported in `documentCoverage`.
    #[serde(default)]
    pub document_id: Option<String>,
    /// Ask for each suggestion's readings (`suggestions[].analyses`); absent or false leaves them out.
    #[serde(default)]
    pub include_analyses: bool,
    /// Optional Morph-LM penalty weight in edit units per nat (`0.0..=1000.0`). Absent uses `[morphlm].lm_units_per_nat` (`0.0` by default).
    #[serde(default)]
    pub lm_units_per_nat: Option<f64>,
    /// Optional Morph-LM affix-head NLL multiplier (finite and >= 0). Absent uses the S0 default (0.0).
    #[serde(default)]
    pub lm_affix_weight: Option<f64>,
    /// Optional Morph-LM Bayes context-lift coefficient in [0.0, 1.0]. Absent uses the S0 default (0.0).
    #[serde(default)]
    pub lm_bayes_lift_alpha: Option<f64>,
    /// Optional Morph-LM predictive entropy gate strength in [0.0, 1.0]. Absent uses the S0 default (0.0).
    #[serde(default)]
    pub lm_entropy_gate_strength: Option<f64>,
    /// Optional Morph-LM logit temperature (finite and > 0.0 with finite reciprocal). Absent uses the S0 default (1.0).
    #[serde(default)]
    pub lm_temperature: Option<f64>,
    /// Optional tokens immediately preceding the target word for contextual Morph-LM scoring (bounded to +/-16 tokens / `max_seq_len`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_left: Vec<String>,
    /// Optional tokens immediately following the target word for contextual Morph-LM scoring (bounded to +/-16 tokens / `max_seq_len`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_right: Vec<String>,
}

fn out_of_range(field: &str, least: u64, most: u64) -> String {
    format!("\"{field}\" must be an integer from {least} to {most}")
}

impl SuggestRequest {
    /// Returns the sanitized `MorphLmScoringConfig`, filling omitted fields from `defaults`.
    #[cfg(feature = "morphlm")]
    pub fn morphlm_scoring_config_with_defaults(
        &self,
        defaults: crate::ranking::MorphLmScoringConfig,
    ) -> crate::ranking::MorphLmScoringConfig {
        crate::ranking::MorphLmScoringConfig {
            affix_weight: self.lm_affix_weight.unwrap_or(defaults.affix_weight),
            bayes_lift_alpha: self
                .lm_bayes_lift_alpha
                .unwrap_or(defaults.bayes_lift_alpha),
            entropy_gate_strength: self
                .lm_entropy_gate_strength
                .unwrap_or(defaults.entropy_gate_strength),
            temperature: self.lm_temperature.unwrap_or(defaults.temperature),
        }
        .sanitized()
    }

    /// Returns the sanitized `MorphLmScoringConfig`, filling S0 defaults for any omitted fields.
    #[cfg(feature = "morphlm")]
    pub fn morphlm_scoring_config(&self) -> crate::ranking::MorphLmScoringConfig {
        self.morphlm_scoring_config_with_defaults(crate::ranking::MorphLmScoringConfig::default())
    }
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
        in_range("timeoutMs", self.timeout_ms, 0, MAX_TIMEOUT_MS)?;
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
        if let Some(weight) = self.lm_units_per_nat {
            if !weight.is_finite()
                || !(0.0..=crate::suggest_weights::MAX_LM_UNITS).contains(&weight)
            {
                return Err(format!(
                    "\"lmUnitsPerNat\" must be a finite number from 0 to {}",
                    crate::suggest_weights::MAX_LM_UNITS
                ));
            }
        }
        if let Some(v) = self.lm_affix_weight {
            if !v.is_finite() || v < 0.0 {
                return Err("\"lmAffixWeight\" must be a finite number >= 0".to_string());
            }
        }
        if let Some(v) = self.lm_bayes_lift_alpha {
            if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                return Err("\"lmBayesLiftAlpha\" must be a finite number from 0 to 1".to_string());
            }
        }
        if let Some(v) = self.lm_entropy_gate_strength {
            if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                return Err(
                    "\"lmEntropyGateStrength\" must be a finite number from 0 to 1".to_string(),
                );
            }
        }
        if let Some(v) = self.lm_temperature {
            if !v.is_finite() || v <= 0.0 || !(1.0 / v).is_finite() {
                return Err(
                    "\"lmTemperature\" must be a finite positive number with a finite reciprocal"
                        .to_string(),
                );
            }
        }
        if let Some(first) = self.first_answer_ms {
            let timeout = self.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
            if timeout == 0 {
                if !(1..MAX_TIMEOUT_MS).contains(&first) {
                    return Err(format!(
                        "\"firstAnswerMs\" must be an integer from 1 to {}",
                        MAX_TIMEOUT_MS - 1
                    ));
                }
            } else if first < 1 || first >= timeout {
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

/// One morpheme of a suggestion's reading, as a person reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SuggestMorph {
    /// The morpheme's display form in NFC.
    pub form: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gloss: Option<String>,
    /// A root's part of speech; absent for an affix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// The id that names the morpheme: a root's entry GUID, `pgl_...` id or authored key, an affix's authored key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_id: Option<String>,
}

/// One reading of a suggested word, its morphemes in surface order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SuggestReading {
    pub morphs: Vec<SuggestMorph>,
}

/// Which counts and models ranked a `suggest` group.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ScoringBasis {
    /// Word-shape training counts.
    pub training_shape: bool,
    /// Training surface-word counts.
    pub word_counts: bool,
    /// The open document's word-shape counts.
    pub document_shape: bool,
    /// The open document's surface-word counts.
    pub document_words: bool,
    /// A morphological language model with a nonzero weight.
    pub morph_lm: bool,
}

impl ScoringBasis {
    /// Whether any counts ranked the group.
    pub fn counts_loaded(self) -> bool {
        self.training_shape || self.word_counts || self.document_shape || self.document_words
    }
}

/// One suggestion: a word the grammar accepts.
#[derive(Debug, Clone, PartialEq, Serialize)]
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
    /// Who vouches for the word when a person does: `wordlist` (their accepted list or a Tier-0 `[overrides]` entry, including grammar/dictionary targets emitted by an override) or `fieldworks` (a FieldWorks `correct` mark). Absent for a word the grammar or the dictionary found on its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    /// The suggestion's score, always present; lower is better, and sorting by `cost` gives the order sent. It is the weights' offset for its edit count, the total of its edits' costs (a `costTable`'s, or 1.0 per edit without one), the weights' variant cost, what morpheme counts add, and (when Layer-1 surface-word weights are active) a shared `+max_surface_word_bonus - surface_word_bonus` shift keeping all candidates comparable within the reply without 0-clamping (`docs/formats/suggest-weights.md`). With the default weights a case or diacritic variant costs 0, a one-edit suggestion its edits' costs, a two-edit suggestion 101 more, and a vouched-only word its offset plus scaled edit cost (`vouched_cost_scale = 1.0` by default) with a doc-only bonus clamped to preserve 0-edit dominance; exact cost ties prefer grammar words over vouched-only entries. For a dictionary group `cost` is not a sort key: the pack's order stands.
    #[serde(rename = "cost", serialize_with = "serialize_cost")]
    #[cfg_attr(feature = "schema", schemars(with = "f64"))]
    pub cost_units: u64,
    /// The natural log of the word's probability under the loaded word-shape counts; absent without them. Not comparable as a share across suggestions.
    #[serde(rename = "logProb", default, skip_serializing_if = "Option::is_none")]
    pub log_prob: Option<f64>,
    /// The word's readings, when `includeAnalyses` asked and the grammar judged the whole word.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analyses: Option<Vec<SuggestReading>>,
    /// Whether the search accepted the whole word with a grammar verdict. Never sent.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub(crate) has_verdict: bool,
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
    /// Whether this suggestion came from a Tier-0 `misspelled -> intended` override. Never sent.
    #[serde(skip)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub(crate) from_override: bool,
}

impl Suggestion {
    /// Final suggestion score in edit units (`cost_units / UNIT`).
    pub fn cost(&self) -> f64 {
        self.cost_units as f64 / cost_table::UNIT as f64
    }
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
    /// The most full-ball edits this group's search made: for a grammar `maxEdits` (at most 1 without the screen, though `maxEdits >= 2` still runs the bounded O(L) structured d=2 fast-path and may return `edits: 2` suggestions), for a dictionary `maxEdits` capped by the pack manifest's `max_edit_distance`.
    pub max_edits_applied: u64,
    /// A grammar's, by `cost`; a tie keeps the search's order, which is by kind and edits, then word with a `costTable` or generation order without one. A dictionary's: the pack's order with candidates containing whitespace after every single-word candidate.
    pub suggestions: Vec<Suggestion>,
    /// True when every candidate the request allowed was tried, or when a clean tier-confidence early stop skipped edit-2 because earlier hits are guaranteed to outrank every edit-2 candidate.
    pub complete: bool,
    /// Why the search stopped early: `deadline`, `cancelled`, `max_suggestions`, or `work_limit` (the request's `maxCandidates` candidates were tried or made, a `costTable` request's candidate pool reached its cap, `cost_candidates_capped`, or the root n-gram fallback hit a cap, `root_ngram_capped`). A pool whose generation ran out of time (`cost_generation_stopped`) says `deadline`, or `cancelled` after a cancel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
    /// What cut a candidate verification or the candidate list short: `capped`, `capture_capped`, `timed_out`, `diacritic_variants_capped` (the 512-variant cap, or the 64-item Tier-0 tail cap once `1 <= found < maxSuggestions` while later tiers still run), `cost_candidates_capped` (the candidate pool of a `costTable` request reached its cap), `cost_generation_stopped` (edit-2 generation ran out of the time left once edit-1 was verified, was cancelled, or made `maxCandidates` unique edit candidates), and `root_ngram_capped` (the bounded root n-gram fallback hit a posting, top-root, affix-margin, Pass C, generation, or candidate cap); and why an edit tier fell back to screening candidate by candidate: `ball_capped` (a screen cap, alongside a per-phase `ball_capped_<phase>_<reason>` code when known, or `ball_capped_strings`), `ball_off_alphabet` (the word, or at two edits an alphabet letter, has no tape symbol), `ball_stopped` (an edit-1 or edit-2 ball overran its share of the time, alongside a per-phase `ball_stopped_<phase>` code when known) or `ball_undecided`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<String>,
    /// Candidates verified (or tried in tier 0); screened-out misses are counted only in `screenedOut`.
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
    /// Whether any counts ranked this group; false means order and `cost` come from edits and weights alone.
    pub counts_loaded: bool,
    /// Which counts and models ranked this group.
    pub scoring_basis: ScoringBasis,
    /// Per-group screen state, emitted when the session holds multiple grammars (`N > 1`). Omitted when `N == 1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<ScreenState>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// The answer to `suggest`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SuggestAnswer {
    /// The word in NFC.
    pub word: String,
    /// Why the screen did or did not back the search: `used`, or `building` (the background build is not done; the answer did not wait), `absent` (a build without the screen), `refused` (the grammar's layers), `tooCostly` (screening a candidate would cost about as much as parsing it), `rootsSupplied` (the lexicon holds supplied roots that the screen's root-only overlay cannot hold) or `failed` (the build thread died); every state but `used` caps exhaustive edits at 1 (though when `maxEdits >= 2` and earlier tiers find nothing, the bounded root n-gram fallback may still return `edits: 2`). Describes the grammar screen only: absent when no language of the answer is a grammar's, and a client must not read absence as "slow".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen: Option<ScreenState>,
    /// Coverage state (`"complete"` or `"partial"`) of the `documentId` requested, absent when `documentId` was omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_coverage: Option<CoverageState>,
    /// The most full-ball edits any group's search made (each group's own is `results[].maxEditsApplied`; without the screen, `maxEdits >= 2` still runs the bounded O(L) structured d=2 fast-path).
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
        "request": SuggestRequest::REQUEST_FIELDS,
        "sources": ["grammar", "dictionary", "fieldworks"],
        "statuses": ["suggestions", "none", "accepted", "unknown-language"],
        "kinds": ["case", "diacritic", "edit", "script"],
        "errors": SuggestRequest::ERROR_CODES,
        "reasons": ["document_unknown"],
        "documentCoverage": ["complete", "partial"],
        "stopReasons": StopReason::codes(&[StopReason::Deadline, StopReason::Cancelled, StopReason::MaxSuggestions, StopReason::WorkLimit, StopReason::Stage]),
        "stages": true,
        "morphlm": cfg!(feature = "morphlm"),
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
        "screenPrefilter": true,
    })
}
