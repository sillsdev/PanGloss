//! `wordStates`: classify and count a text's words into one deterministic state per word in a single pass.
//!
//! Runs either over precomputed parse rows (requiring matching provenance digests) or directly
//! against the loaded grammar and supplied lexicon in one read-only session run. Word lists
//! (`accepted`/`ignored`) and spelling marks are never consulted, so list membership never counts
//! as parsed.

use std::collections::{BTreeMap, BTreeSet};

use pg_analyzer::rewrite::lowercase_for_locale;
use pg_parse::{AnalysisProvenance, WordAnalysis};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, ErrorCode, OpRequest};
use crate::ops::ServiceOp;
use crate::session::Session;
use crate::session_slot::sha256_hex;
use crate::verdict::casing_locale;

/// Output document schema identifier for `wordStates`.
pub const SCHEMA: &str = "pangloss.word-states";
/// Output document schema version for `wordStates`.
pub const SCHEMA_VERSION: u32 = 1;
/// Most word-count entries accepted in one `wordStates` request.
pub const MAX_WORDS: usize = 65_536;
const OP_VERSION: u32 = 1;
const UNSPECIFIED_REASON: &str = "unspecified";

impl ServiceOp for WordStatesRequest {
    const NAME: &'static str = "wordStates";
    const PANIC_MESSAGE: &'static str = "word states classification panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &[
        "words",
        "judgements",
        "rows",
        "rowsProvenance",
        "expectedProvenance",
        "language",
        "grammarId",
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
        let slot = session.resolve_grammar(self.language.as_deref(), self.grammar_id.as_deref())?;
        run_slot(session, slot, &self, bounds)
            .map(|body| (slot, AnswerBody::WordStates(Box::new(body))))
    }
}

/// The `interfaces.serveOps.wordStates` capability object.
pub fn describe() -> Value {
    json!({
        "version": OP_VERSION,
        "readOnly": true,
        "serveOnly": true,
        "request": WordStatesRequest::REQUEST_FIELDS,
        "outputSchema": SCHEMA,
        "outputSchemaVersion": SCHEMA_VERSION,
        "errors": WordStatesRequest::ERROR_CODES,
        "errorCodes": WordStatesRequest::ERROR_CODES,
        "reasons": ["provenance_mismatch", "invalid_input"],
        "limits": {"maxWords": MAX_WORDS, "maxRows": MAX_WORDS},
    })
}

/// A `wordStates` request: count from finished `rows` or parse live against the loaded session.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WordStatesRequest {
    /// Text words with positive token counts (up to 65,536). NFC-equivalent forms are merged.
    pub words: Vec<WordCountInput>,
    /// Host-supplied judgements (`setAside`, `grammarGaps`, `confirmedDiacritics`).
    #[serde(default)]
    pub judgements: WordStateJudgements,
    /// Optional finished parse rows (`pangloss.parse-analysis` shape). Requires `rowsProvenance`.
    #[serde(default)]
    pub rows: Option<Vec<WordStateParseRow>>,
    /// Provenance stamp recorded alongside `rows`; required when `rows` is present.
    #[serde(default)]
    pub rows_provenance: Option<WordStateProvenanceStamp>,
    /// Optional expected provenance to verify `rowsProvenance` against; defaults to session identity.
    #[serde(default)]
    pub expected_provenance: Option<WordStateProvenanceStamp>,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

impl OpRequest for WordStatesRequest {
    fn validate(&self) -> Result<(), String> {
        if self.words.len() > MAX_WORDS {
            return Err(format!("\"words\" exceeds maximum of {MAX_WORDS} entries"));
        }
        for (idx, item) in self.words.iter().enumerate() {
            if item.word.is_empty() {
                return Err(format!("\"words[{idx}].word\" must not be empty"));
            }
            if item.count == 0 {
                return Err(format!("\"words[{idx}].count\" must be at least 1"));
            }
        }
        if let Some(rows) = &self.rows {
            if rows.len() > MAX_WORDS {
                return Err(format!("\"rows\" exceeds maximum of {MAX_WORDS} entries"));
            }
            if self.rows_provenance.is_none() {
                return Err("\"rowsProvenance\" is required when \"rows\" is provided".to_string());
            }
        } else {
            if self.rows_provenance.is_some() {
                return Err("\"rowsProvenance\" requires \"rows\"".to_string());
            }
            if self.expected_provenance.is_some() {
                return Err("\"expectedProvenance\" requires \"rows\"".to_string());
            }
        }
        if let Some(stamp) = &self.rows_provenance {
            validate_stamp("rowsProvenance", stamp)?;
        }
        if let Some(stamp) = &self.expected_provenance {
            validate_stamp("expectedProvenance", stamp)?;
        }
        validate_judgements(&self.judgements)?;
        Ok(())
    }
}

/// One distinct wordform and its running token count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WordCountInput {
    pub word: String,
    pub count: u64,
}

/// Host judgements controlling `setAside`, `grammarGap`, and diacritic confirmation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WordStateJudgements {
    /// Words judged not valid for this text, with optional host reason labels.
    #[serde(default)]
    pub set_aside: Vec<SetAsideEntry>,
    /// Words judged to be grammar gaps (compared in NFC).
    #[serde(default)]
    pub grammar_gaps: Vec<String>,
    /// Confirmed diacritic corrections (compared in NFC).
    #[serde(default)]
    pub confirmed_diacritics: Vec<ConfirmedDiacritic>,
}

/// One word set aside as invalid for this text, with an optional host reason label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SetAsideEntry {
    pub word: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// A confirmed diacritic correction pair (`word` -> `target`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ConfirmedDiacritic {
    pub word: String,
    pub target: String,
}

/// Provenance stamp tying parse rows to one engine version, grammar digest, and stems digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WordStateProvenanceStamp {
    pub pangloss_version: String,
    pub grammar_digest: String,
    pub stems_digest: String,
}

/// One morph in a finished parse reading (`pangloss.parse-analysis` compatible).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct WordStateMorph {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supplied_entry: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guessed_string: Option<String>,
}

/// One reading in a finished parse row (`pangloss.parse-analysis` compatible).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct WordStateReading {
    #[serde(default)]
    pub morphs: Vec<WordStateMorph>,
}

/// Kind of single correction leading a rejected word to a parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum WordStateCorrectionKind {
    Case,
    Script,
    Diacritic,
}

/// A single spelling/script/case correction attached to a parse row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WordStateCorrection {
    pub kind: WordStateCorrectionKind,
    pub target: String,
    #[serde(default)]
    pub uses_supplied_entry: bool,
}

/// Outcome of the fix search on a parse row when no single correction was applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum WordStateFixStatus {
    Ambiguous,
    Incomplete,
    Deadline,
}

/// One word's finished parse row (`pangloss.parse-analysis` rows deserialize directly).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct WordStateParseRow {
    pub word: String,
    #[serde(default)]
    pub analyses: Vec<WordStateReading>,
    #[serde(default)]
    pub capped: bool,
    #[serde(default)]
    pub timed_out: bool,
    #[serde(default)]
    pub invalid_shape: bool,
    #[serde(default)]
    pub screened: bool,
    #[serde(default)]
    pub not_parsed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correction: Option<WordStateCorrection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix_status: Option<WordStateFixStatus>,
}

/// Final classification state of one word, in strict precedence order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum WordState {
    SetAside,
    Parses,
    NeedsStem,
    Unfinished,
    GrammarGap,
    NotJudged,
}

/// Why a word landed in `unfinished`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum UnfinishedReason {
    Capped,
    TimedOut,
    InvalidShape,
    Screened,
    NotParsed,
    FixIncomplete,
    FixDeadline,
}

/// Distinct (`types`) and running (`tokens`) word counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct StateCount {
    pub types: u64,
    pub tokens: u64,
}

impl StateCount {
    fn add(&mut self, tokens: u64) {
        self.types = self.types.saturating_add(1);
        self.tokens = self.tokens.saturating_add(tokens);
    }
}

/// Per-state counts for all six states.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct StateCounts {
    pub set_aside: StateCount,
    pub parses: StateCount,
    pub needs_stem: StateCount,
    pub unfinished: StateCount,
    pub grammar_gap: StateCount,
    pub not_judged: StateCount,
}

/// Covered out of valid total.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct CoverageRatio {
    pub covered: u64,
    pub total: u64,
}

/// Coverage figure in both distinct (`types`) and running (`tokens`) words.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct CoverageFigure {
    pub types: CoverageRatio,
    pub tokens: CoverageRatio,
}

/// Both coverage figures over the same valid-word totals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct CoverageSummary {
    pub without_added_stems: CoverageFigure,
    pub with_added_stems: CoverageFigure,
}

/// Counts of words that parsed via a single correction.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct CorrectionCounts {
    pub case: StateCount,
    pub script: StateCount,
    pub diacritic: StateCount,
}

/// A set-aside word that nevertheless parsed (kept as `setAside`, never counted as stale).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SetAsideParseEntry {
    pub word: String,
    pub count: u64,
    pub reason: String,
    /// `parses` if a grammar-only reading exists, else `needsStem`.
    pub kind: WordState,
}

/// Stale judgements detected in this run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct StaleJudgements {
    pub grammar_gaps: Vec<String>,
    pub diacritic_fixes: Vec<ConfirmedDiacritic>,
    pub total: usize,
}

/// A diacritic correction offered for a word without a confirming judgement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct UnconfirmedDiacritic {
    pub word: String,
    pub target: String,
    pub count: u64,
    pub uses_supplied_entry: bool,
}

/// Classified result for one distinct word.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct WordStateEntry {
    pub word: String,
    pub count: u64,
    pub state: WordState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correction: Option<WordStateCorrection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unfinished_reason: Option<UnfinishedReason>,
}

/// SHA-256 hashes of the three canonical inputs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct WordStateInputHashes {
    pub words_sha256: String,
    pub stems_sha256: String,
    pub judgements_sha256: String,
}

/// Full provenance metadata echoed in every `wordStates` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct WordStateProvenance {
    pub pangloss_version: String,
    pub grammar_digest: String,
    pub stems_digest: String,
    pub inputs: WordStateInputHashes,
}

/// Complete answer document for `wordStates`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct WordStatesAnswer {
    pub schema: String,
    pub schema_version: u32,
    pub words: Vec<WordStateEntry>,
    pub states: StateCounts,
    pub valid_words: StateCount,
    pub all_words: StateCount,
    pub coverage: CoverageSummary,
    pub set_aside_by_reason: BTreeMap<String, StateCount>,
    pub set_aside_that_parse: Vec<SetAsideParseEntry>,
    pub stale_judgements: StaleJudgements,
    pub corrections: CorrectionCounts,
    pub unconfirmed_diacritics: Vec<UnconfirmedDiacritic>,
    pub provenance: WordStateProvenance,
}

/// Pure input bundle for `classify_word_states`.
#[derive(Debug, Clone)]
pub struct WordStatesInput<'a> {
    pub words: &'a [WordCountInput],
    pub judgements: &'a WordStateJudgements,
    pub rows: &'a [WordStateParseRow],
    pub rows_provenance: &'a WordStateProvenanceStamp,
    pub expected_provenance: &'a WordStateProvenanceStamp,
}

/// Typed error returned by `classify_word_states`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WordStatesError {
    InvalidInput(String),
    ProvenanceMismatch(String),
}

impl std::fmt::Display for WordStatesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidInput(msg) | Self::ProvenanceMismatch(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for WordStatesError {}

fn nfc(text: &str) -> String {
    text.nfc().collect()
}

fn normalize_reason(reason: Option<&str>) -> String {
    match reason.map(str::trim) {
        Some(r) if !r.is_empty() => r.to_string(),
        _ => UNSPECIFIED_REASON.to_string(),
    }
}

fn validate_stamp(label: &str, stamp: &WordStateProvenanceStamp) -> Result<(), String> {
    if stamp.pangloss_version.trim().is_empty() {
        return Err(format!("\"{label}.panglossVersion\" must not be empty"));
    }
    if stamp.grammar_digest.trim().is_empty() {
        return Err(format!("\"{label}.grammarDigest\" must not be empty"));
    }
    if stamp.stems_digest.trim().is_empty() {
        return Err(format!("\"{label}.stemsDigest\" must not be empty"));
    }
    Ok(())
}

fn validate_judgements(judgements: &WordStateJudgements) -> Result<(), String> {
    let mut seen_aside: BTreeMap<String, String> = BTreeMap::new();
    for (idx, entry) in judgements.set_aside.iter().enumerate() {
        if entry.word.is_empty() {
            return Err(format!(
                "\"judgements.setAside[{idx}].word\" must not be empty"
            ));
        }
        let key = nfc(&entry.word);
        let reason = normalize_reason(entry.reason.as_deref());
        if let Some(prev) = seen_aside.insert(key, reason.clone()) {
            if prev != reason {
                return Err(format!(
                    "conflicting setAside reasons for {:?}: {:?} vs {:?}",
                    entry.word, prev, reason
                ));
            }
        }
    }
    for (idx, gap) in judgements.grammar_gaps.iter().enumerate() {
        if gap.is_empty() {
            return Err(format!(
                "\"judgements.grammarGaps[{idx}]\" must not be empty"
            ));
        }
    }
    for (idx, pair) in judgements.confirmed_diacritics.iter().enumerate() {
        if pair.word.is_empty() || pair.target.is_empty() {
            return Err(format!(
                "\"judgements.confirmedDiacritics[{idx}]\" requires non-empty word and target"
            ));
        }
    }
    Ok(())
}

fn check_provenance(
    rows: &WordStateProvenanceStamp,
    expected: &WordStateProvenanceStamp,
) -> Result<(), WordStatesError> {
    let mut mismatches = Vec::new();
    if rows.pangloss_version != expected.pangloss_version {
        mismatches.push(format!(
            "panglossVersion (rows {:?} != expected {:?})",
            rows.pangloss_version, expected.pangloss_version
        ));
    }
    if rows.grammar_digest != expected.grammar_digest {
        mismatches.push(format!(
            "grammarDigest (rows {:?} != expected {:?})",
            rows.grammar_digest, expected.grammar_digest
        ));
    }
    if rows.stems_digest != expected.stems_digest {
        mismatches.push(format!(
            "stemsDigest (rows {:?} != expected {:?})",
            rows.stems_digest, expected.stems_digest
        ));
    }
    if mismatches.is_empty() {
        Ok(())
    } else {
        Err(WordStatesError::ProvenanceMismatch(format!(
            "parse row provenance mismatch: {}",
            mismatches.join(", ")
        )))
    }
}

struct ReadingSummary {
    has_grammar: bool,
    has_supplied: bool,
}

fn summarize_readings(row: &WordStateParseRow) -> ReadingSummary {
    let mut summary = ReadingSummary {
        has_grammar: false,
        has_supplied: false,
    };
    for reading in &row.analyses {
        if reading.morphs.iter().any(|m| m.guessed_string.is_some()) {
            continue;
        }
        if reading.morphs.iter().any(|m| m.supplied_entry.is_some()) {
            summary.has_supplied = true;
        } else {
            summary.has_grammar = true;
        }
    }
    summary
}

fn unfinished_reason(row: Option<&WordStateParseRow>) -> Option<UnfinishedReason> {
    let Some(row) = row else {
        return Some(UnfinishedReason::NotParsed);
    };
    if row.not_parsed {
        Some(UnfinishedReason::NotParsed)
    } else if row.screened {
        Some(UnfinishedReason::Screened)
    } else if row.timed_out {
        Some(UnfinishedReason::TimedOut)
    } else if row.capped {
        Some(UnfinishedReason::Capped)
    } else if row.invalid_shape {
        Some(UnfinishedReason::InvalidShape)
    } else {
        match row.fix_status {
            Some(WordStateFixStatus::Deadline) => Some(UnfinishedReason::FixDeadline),
            Some(WordStateFixStatus::Incomplete) => Some(UnfinishedReason::FixIncomplete),
            Some(WordStateFixStatus::Ambiguous) | None => None,
        }
    }
}

fn canonical_hashes(
    merged_words: &BTreeMap<String, (String, u64)>,
    stems_digest: &str,
    set_aside: &BTreeMap<String, String>,
    grammar_gaps: &BTreeSet<String>,
    confirmed_diacritics: &BTreeSet<(String, String)>,
) -> WordStateInputHashes {
    let words_vec: Vec<(&str, u64)> = merged_words
        .iter()
        .map(|(k, (_, c))| (k.as_str(), *c))
        .collect();
    let set_aside_vec: Vec<(&str, &str)> = set_aside
        .iter()
        .map(|(w, r)| (w.as_str(), r.as_str()))
        .collect();
    let gaps_vec: Vec<&str> = grammar_gaps.iter().map(String::as_str).collect();
    let diacritics_vec: Vec<(&str, &str)> = confirmed_diacritics
        .iter()
        .map(|(w, t)| (w.as_str(), t.as_str()))
        .collect();
    let judgements_payload = json!({
        "setAside": set_aside_vec,
        "grammarGaps": gaps_vec,
        "confirmedDiacritics": diacritics_vec,
    });
    WordStateInputHashes {
        words_sha256: sha256_hex(&serde_json::to_vec(&words_vec).expect("words hash serializes")),
        stems_sha256: sha256_hex(stems_digest.as_bytes()),
        judgements_sha256: sha256_hex(
            &serde_json::to_vec(&judgements_payload).expect("judgements hash serializes"),
        ),
    }
}

/// Pure, stateless classifier and counter over finished parse rows and host judgements.
pub fn classify_word_states(
    input: &WordStatesInput<'_>,
) -> Result<WordStatesAnswer, WordStatesError> {
    validate_stamp("rowsProvenance", input.rows_provenance)
        .map_err(WordStatesError::InvalidInput)?;
    validate_stamp("expectedProvenance", input.expected_provenance)
        .map_err(WordStatesError::InvalidInput)?;
    validate_judgements(input.judgements).map_err(WordStatesError::InvalidInput)?;
    check_provenance(input.rows_provenance, input.expected_provenance)?;

    // Merge NFC-equivalent spellings while preserving case distinctions (`Evler` vs `evler`).
    let mut merged_words: BTreeMap<String, (String, u64)> = BTreeMap::new();
    for item in input.words {
        if item.word.is_empty() {
            return Err(WordStatesError::InvalidInput(
                "word must not be empty".to_string(),
            ));
        }
        if item.count == 0 {
            return Err(WordStatesError::InvalidInput(format!(
                "count for {:?} must be at least 1",
                item.word
            )));
        }
        let key = nfc(&item.word);
        merged_words
            .entry(key)
            .and_modify(|(_, count)| *count = count.saturating_add(item.count))
            .or_insert_with(|| (item.word.clone(), item.count));
    }

    let mut row_map: BTreeMap<String, &WordStateParseRow> = BTreeMap::new();
    for row in input.rows {
        let key = nfc(&row.word);
        if row_map.insert(key, row).is_some() {
            return Err(WordStatesError::InvalidInput(format!(
                "duplicate parse row for {:?}",
                row.word
            )));
        }
    }

    let set_aside: BTreeMap<String, String> = input
        .judgements
        .set_aside
        .iter()
        .map(|e| (nfc(&e.word), normalize_reason(e.reason.as_deref())))
        .collect();
    let grammar_gaps: BTreeSet<String> = input
        .judgements
        .grammar_gaps
        .iter()
        .map(|w| nfc(w))
        .collect();
    let confirmed_diacritics: BTreeSet<(String, String)> = input
        .judgements
        .confirmed_diacritics
        .iter()
        .map(|p| (nfc(&p.word), nfc(&p.target)))
        .collect();

    let mut states = StateCounts::default();
    let mut set_aside_by_reason: BTreeMap<String, StateCount> = BTreeMap::new();
    let mut set_aside_that_parse = Vec::new();
    let mut stale_gaps = BTreeSet::new();
    let mut unfinished_words = BTreeSet::new();
    let mut offered_diacritics = BTreeSet::new();
    let mut unconfirmed_diacritics = Vec::new();
    let mut corrections = CorrectionCounts::default();
    let mut words = Vec::with_capacity(merged_words.len());

    for (key, (display, count)) in &merged_words {
        let row = row_map.get(key).copied();
        let is_set_aside = set_aside.contains_key(key);
        let (parse_kind, applied_correction) = classify_parse(
            key,
            display,
            *count,
            row,
            is_set_aside,
            &confirmed_diacritics,
            &mut offered_diacritics,
            &mut unconfirmed_diacritics,
        );

        if let Some(reason) = set_aside.get(key) {
            states.set_aside.add(*count);
            set_aside_by_reason
                .entry(reason.clone())
                .or_default()
                .add(*count);
            if let Some(kind) = parse_kind {
                set_aside_that_parse.push(SetAsideParseEntry {
                    word: display.clone(),
                    count: *count,
                    reason: reason.clone(),
                    kind,
                });
            }
            words.push(WordStateEntry {
                word: display.clone(),
                count: *count,
                state: WordState::SetAside,
                reason: Some(reason.clone()),
                correction: None,
                unfinished_reason: None,
            });
            continue;
        }

        let (state, unfin) = match parse_kind {
            Some(WordState::Parses) => {
                states.parses.add(*count);
                record_correction(&mut corrections, applied_correction.as_ref(), *count);
                if grammar_gaps.contains(key) {
                    stale_gaps.insert(key.clone());
                }
                (WordState::Parses, None)
            }
            Some(WordState::NeedsStem) => {
                states.needs_stem.add(*count);
                record_correction(&mut corrections, applied_correction.as_ref(), *count);
                if grammar_gaps.contains(key) {
                    stale_gaps.insert(key.clone());
                }
                (WordState::NeedsStem, None)
            }
            _ => {
                if let Some(why) = unfinished_reason(row) {
                    unfinished_words.insert(key.clone());
                    states.unfinished.add(*count);
                    (WordState::Unfinished, Some(why))
                } else if grammar_gaps.contains(key) {
                    states.grammar_gap.add(*count);
                    (WordState::GrammarGap, None)
                } else {
                    states.not_judged.add(*count);
                    (WordState::NotJudged, None)
                }
            }
        };

        words.push(WordStateEntry {
            word: display.clone(),
            count: *count,
            state,
            reason: None,
            correction: applied_correction,
            unfinished_reason: unfin,
        });
    }

    let stale_diacritics: Vec<ConfirmedDiacritic> = confirmed_diacritics
        .iter()
        .filter(|(w, t)| {
            merged_words.contains_key(w)
                && !set_aside.contains_key(w)
                && !unfinished_words.contains(w)
                && !offered_diacritics.contains(&(w.clone(), t.clone()))
        })
        .map(|(w, t)| ConfirmedDiacritic {
            word: w.clone(),
            target: t.clone(),
        })
        .collect();
    let stale_grammar_gaps: Vec<String> = stale_gaps.into_iter().collect();
    let stale_total = stale_grammar_gaps
        .len()
        .saturating_add(stale_diacritics.len());

    let valid_words = StateCount {
        types: states
            .parses
            .types
            .saturating_add(states.needs_stem.types)
            .saturating_add(states.unfinished.types)
            .saturating_add(states.grammar_gap.types)
            .saturating_add(states.not_judged.types),
        tokens: states
            .parses
            .tokens
            .saturating_add(states.needs_stem.tokens)
            .saturating_add(states.unfinished.tokens)
            .saturating_add(states.grammar_gap.tokens)
            .saturating_add(states.not_judged.tokens),
    };
    let all_words = StateCount {
        types: valid_words.types.saturating_add(states.set_aside.types),
        tokens: valid_words.tokens.saturating_add(states.set_aside.tokens),
    };
    let coverage = CoverageSummary {
        without_added_stems: CoverageFigure {
            types: CoverageRatio {
                covered: states.parses.types,
                total: valid_words.types,
            },
            tokens: CoverageRatio {
                covered: states.parses.tokens,
                total: valid_words.tokens,
            },
        },
        with_added_stems: CoverageFigure {
            types: CoverageRatio {
                covered: states.parses.types.saturating_add(states.needs_stem.types),
                total: valid_words.types,
            },
            tokens: CoverageRatio {
                covered: states
                    .parses
                    .tokens
                    .saturating_add(states.needs_stem.tokens),
                total: valid_words.tokens,
            },
        },
    };
    let inputs = canonical_hashes(
        &merged_words,
        &input.rows_provenance.stems_digest,
        &set_aside,
        &grammar_gaps,
        &confirmed_diacritics,
    );

    Ok(WordStatesAnswer {
        schema: SCHEMA.to_string(),
        schema_version: SCHEMA_VERSION,
        words,
        states,
        valid_words,
        all_words,
        coverage,
        set_aside_by_reason,
        set_aside_that_parse,
        stale_judgements: StaleJudgements {
            grammar_gaps: stale_grammar_gaps,
            diacritic_fixes: stale_diacritics,
            total: stale_total,
        },
        corrections,
        unconfirmed_diacritics,
        provenance: WordStateProvenance {
            pangloss_version: input.rows_provenance.pangloss_version.clone(),
            grammar_digest: input.rows_provenance.grammar_digest.clone(),
            stems_digest: input.rows_provenance.stems_digest.clone(),
            inputs,
        },
    })
}

#[allow(clippy::too_many_arguments)]
fn classify_parse(
    key: &str,
    display: &str,
    count: u64,
    row: Option<&WordStateParseRow>,
    is_set_aside: bool,
    confirmed_diacritics: &BTreeSet<(String, String)>,
    offered_diacritics: &mut BTreeSet<(String, String)>,
    unconfirmed_diacritics: &mut Vec<UnconfirmedDiacritic>,
) -> (Option<WordState>, Option<WordStateCorrection>) {
    let Some(row) = row else {
        return (None, None);
    };
    let summary = summarize_readings(row);
    if summary.has_grammar {
        return (Some(WordState::Parses), None);
    }
    if summary.has_supplied {
        return (Some(WordState::NeedsStem), None);
    }
    let Some(corr) = &row.correction else {
        return (None, None);
    };
    let target_nfc = nfc(&corr.target);
    let kind = if corr.uses_supplied_entry {
        WordState::NeedsStem
    } else {
        WordState::Parses
    };
    match corr.kind {
        WordStateCorrectionKind::Case | WordStateCorrectionKind::Script => {
            (Some(kind), Some(corr.clone()))
        }
        WordStateCorrectionKind::Diacritic => {
            let pair = (key.to_string(), target_nfc);
            if !is_set_aside {
                offered_diacritics.insert(pair.clone());
            }
            if confirmed_diacritics.contains(&pair) {
                (Some(kind), Some(corr.clone()))
            } else {
                if !is_set_aside {
                    unconfirmed_diacritics.push(UnconfirmedDiacritic {
                        word: display.to_string(),
                        target: corr.target.clone(),
                        count,
                        uses_supplied_entry: corr.uses_supplied_entry,
                    });
                }
                (None, None)
            }
        }
    }
}

fn record_correction(
    counts: &mut CorrectionCounts,
    correction: Option<&WordStateCorrection>,
    tokens: u64,
) {
    let Some(corr) = correction else {
        return;
    };
    match corr.kind {
        WordStateCorrectionKind::Case => counts.case.add(tokens),
        WordStateCorrectionKind::Script => counts.script.add(tokens),
        WordStateCorrectionKind::Diacritic => counts.diacritic.add(tokens),
    }
}

fn analysis_uses_supplied(analysis: &WordAnalysis) -> Option<String> {
    if let Some(root) = &analysis.supplied_root {
        return Some(root.entry_id.clone());
    }
    if let Some(root) = analysis.morpheme_roots.iter().flatten().next() {
        return Some(root.entry_id.clone());
    }
    match &analysis.provenance {
        AnalysisProvenance::Supplied { entry_id }
        | AnalysisProvenance::SuppliedOverride { entry_id, .. } => Some(entry_id.clone()),
        AnalysisProvenance::Grammar | AnalysisProvenance::Guessed => None,
    }
}

fn readings_from_verdict(structured: &[WordAnalysis]) -> (Vec<WordStateReading>, bool, bool) {
    let mut readings = Vec::new();
    let mut has_grammar = false;
    let mut has_supplied = false;
    for analysis in structured {
        if analysis.guessed {
            continue;
        }
        if let Some(entry_id) = analysis_uses_supplied(analysis) {
            has_supplied = true;
            readings.push(WordStateReading {
                morphs: vec![WordStateMorph {
                    supplied_entry: Some(entry_id),
                    guessed_string: None,
                }],
            });
        } else {
            has_grammar = true;
            readings.push(WordStateReading { morphs: Vec::new() });
        }
    }
    (readings, has_grammar, has_supplied)
}

fn parse_word_live(
    session: &Session,
    slot_idx: usize,
    view: &crate::session::ParseView,
    word: &str,
    locale: Option<&str>,
    bounds: &Bounds,
) -> WordStateParseRow {
    if bounds.is_cancelled() {
        return WordStateParseRow {
            word: word.to_string(),
            not_parsed: true,
            ..Default::default()
        };
    }
    let direct = session.check_word_in_view_of(slot_idx, word, bounds, view);
    if direct.cancelled {
        return WordStateParseRow {
            word: word.to_string(),
            not_parsed: true,
            ..Default::default()
        };
    }
    let (analyses, has_grammar, has_supplied) = readings_from_verdict(&direct.structured);
    if has_grammar || has_supplied {
        return WordStateParseRow {
            word: word.to_string(),
            analyses,
            capped: direct.capped || direct.capture_capped || direct.word_mem_capped,
            timed_out: direct.timed_out,
            invalid_shape: direct.invalid_shape,
            ..Default::default()
        };
    }

    let mut row = WordStateParseRow {
        word: word.to_string(),
        capped: direct.capped || direct.capture_capped || direct.word_mem_capped,
        timed_out: direct.timed_out,
        invalid_shape: direct.invalid_shape,
        ..Default::default()
    };
    if row.capped || row.timed_out {
        return row;
    }

    // Check case folding directly against the grammar without consulting word lists or marks.
    let lower = lowercase_for_locale(word, locale);
    if lower != word {
        let lower_verdict = session.check_word_in_view_of(slot_idx, &lower, bounds, view);
        if lower_verdict.cancelled {
            row.not_parsed = true;
            return row;
        }
        let (_, g, s) = readings_from_verdict(&lower_verdict.structured);
        if g || s {
            row.correction = Some(WordStateCorrection {
                kind: WordStateCorrectionKind::Case,
                target: lower,
                uses_supplied_entry: !g,
            });
            row.invalid_shape = false;
            return row;
        }
        if lower_verdict.stopped() {
            row.capped |= lower_verdict.capped
                || lower_verdict.capture_capped
                || lower_verdict.word_mem_capped;
            row.timed_out |= lower_verdict.timed_out;
            return row;
        }
    }

    // Check script homoglyph repair directly against the grammar (even when `invalid_shape` fired).
    let analysis = session.script_inventory_of(slot_idx).analyse(word);
    if analysis.has_candidate_fix() {
        let mapped: String = analysis.mapped.nfd().collect();
        let script_verdict = session.check_word_in_view_of(slot_idx, &mapped, bounds, view);
        if script_verdict.cancelled {
            row.not_parsed = true;
            return row;
        }
        let (_, g, s) = readings_from_verdict(&script_verdict.structured);
        if g || s {
            row.correction = Some(WordStateCorrection {
                kind: WordStateCorrectionKind::Script,
                target: analysis.mapped,
                uses_supplied_entry: !g,
            });
            row.invalid_shape = false;
            return row;
        }
        if script_verdict.stopped() {
            row.capped |= script_verdict.capped
                || script_verdict.capture_capped
                || script_verdict.word_mem_capped;
            row.timed_out |= script_verdict.timed_out;
            return row;
        }
    }

    if !row.invalid_shape {
        probe_diacritic_fix(session, slot_idx, view, bounds, word, &mut row);
    }
    row
}

// Reuses the shared tier-0 diacritic candidate generator without guessing or consulting word lists.
fn probe_diacritic_fix(
    session: &Session,
    slot_idx: usize,
    view: &crate::session::ParseView,
    bounds: &Bounds,
    word: &str,
    row: &mut WordStateParseRow,
) {
    let alphabet = session.alphabet_of(slot_idx);
    let (cands, tier0_capped) = crate::candidates::tier0(word, alphabet);
    let mut hit: Option<(String, bool)> = None;
    let mut stopped = false;
    let mut ambiguous = false;
    for cand in cands {
        if cand.kind != crate::candidates::Kind::Diacritic {
            continue;
        }
        let verdict = session.check_word_in_view_of(slot_idx, &cand.word, bounds, view);
        if verdict.cancelled {
            row.not_parsed = true;
            return;
        }
        let (_, g, s) = readings_from_verdict(&verdict.structured);
        if g || s {
            let target_nfc = nfc(&cand.word);
            if let Some((prev, _)) = &hit {
                if prev != &target_nfc {
                    ambiguous = true;
                    break;
                }
            } else {
                hit = Some((target_nfc, !g));
            }
            continue;
        }
        if verdict.stopped() {
            stopped = true;
            row.capped |= verdict.capped || verdict.capture_capped || verdict.word_mem_capped;
            row.timed_out |= verdict.timed_out;
        }
    }
    if ambiguous {
        row.fix_status = Some(WordStateFixStatus::Ambiguous);
    } else if stopped || tier0_capped {
        if !row.capped && !row.timed_out {
            row.fix_status = Some(WordStateFixStatus::Incomplete);
        }
    } else if let Some((target, uses_supplied_entry)) = hit {
        row.correction = Some(WordStateCorrection {
            kind: WordStateCorrectionKind::Diacritic,
            target,
            uses_supplied_entry,
        });
    }
}

fn error_from(err: WordStatesError) -> ErrorBody {
    let reason = match err {
        WordStatesError::ProvenanceMismatch(_) => "provenance_mismatch",
        WordStatesError::InvalidInput(_) => "invalid_input",
    };
    ErrorBody::new(ErrorCode::BadRequest, format!("wordStates: {err}")).with_field("reason", reason)
}

/// Answers one `wordStates` request for `slot_idx`.
pub(crate) fn run_slot(
    session: &Session,
    slot_idx: usize,
    request: &WordStatesRequest,
    bounds: &Bounds,
) -> Result<WordStatesAnswer, ErrorBody> {
    if let (Some(rows), Some(rows_prov)) = (&request.rows, &request.rows_provenance) {
        let default_expected = WordStateProvenanceStamp {
            pangloss_version: env!("CARGO_PKG_VERSION").to_string(),
            grammar_digest: session.grammar_id_of(slot_idx).to_string(),
            stems_digest: session.lexicon_content_hash_of(slot_idx),
        };
        let expected = request
            .expected_provenance
            .as_ref()
            .unwrap_or(&default_expected);
        return classify_word_states(&WordStatesInput {
            words: &request.words,
            judgements: &request.judgements,
            rows,
            rows_provenance: rows_prov,
            expected_provenance: expected,
        })
        .map_err(error_from);
    }

    let view = session.parse_view_of(slot_idx);
    let locale = casing_locale(
        bounds.text_policy_of(slot_idx),
        request
            .language
            .as_deref()
            .or_else(|| session.check_language_of(slot_idx)),
    );
    let mut seen = BTreeSet::new();
    let mut rows = Vec::with_capacity(request.words.len());
    for item in &request.words {
        if seen.insert(nfc(&item.word)) {
            rows.push(parse_word_live(
                session, slot_idx, &view, &item.word, locale, bounds,
            ));
        }
    }
    let stamp = WordStateProvenanceStamp {
        pangloss_version: env!("CARGO_PKG_VERSION").to_string(),
        grammar_digest: session.grammar_id_of(slot_idx).to_string(),
        stems_digest: session.lexicon_content_hash_of(slot_idx),
    };
    classify_word_states(&WordStatesInput {
        words: &request.words,
        judgements: &request.judgements,
        rows: &rows,
        rows_provenance: &stamp,
        expected_provenance: &stamp,
    })
    .map_err(error_from)
}

#[cfg(test)]
#[path = "word_states_tests.rs"]
mod tests;
