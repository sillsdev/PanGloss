//! `stems`: how an unknown word could be stored as an added stem. Wire shape and rules:
//! `docs/formats/serve-protocol.md`, "Op `stems`". Mode 1 (`words`, `limit`) proposes stem and class choices for each
//! word, in input order, from one guessing parse over a request-scoped wildcard lexicon
//! ([`pg_lexicon::SuppliedLexiconRuntime::wildcard_morpher`]); mode 2 (`word`, `stem`, `class`) previews one choice over
//! a request-scoped literal preview ([`pg_lexicon::SuppliedLexiconRuntime::preview_morpher`]). Neither touches the
//! session's lexicon, `configHash`, verdicts or verdict cache: guessing is a per-call parse option, not a session setting.

use std::collections::{BTreeMap, HashMap};

use pg_lexicon::{
    preview_root, ClassInfo, ClassSignature, PreviewCandidate, SignatureId, SuppliedLexiconRuntime,
};
use pg_parse::{Morpher, ParseOptions, ParseOutcome, ParseRun, SettleRank, WordAnalysis};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;
use web_time::{Duration, Instant};

use super::check::CaseForm;
use super::stems_detail::{
    self, DetailTarget, StemChoiceDetail, DEFAULT_DETAIL_LIMIT, MAX_DETAIL_LIMIT, MAX_DETAIL_STEMS,
    MAX_DISTINGUISHING_FORMS,
};
use super::stems_rank::StemRanker;
use super::suggest::{limit_code, DEFAULT_TIMEOUT_MS, MAX_TIMEOUT_MS, MAX_WORD_CHARS};
use crate::bounds::Bounds;
use crate::envelope::{ErrorBody, ErrorCode, OpRequest};
use crate::session::Session;
use crate::StopReason;

const VERSION: u32 = 1;
const REQUEST_FIELDS: [&str; 12] = [
    "words",
    "limit",
    "word",
    "stem",
    "class",
    "timeoutMs",
    "documentId",
    "detail",
    "detailStems",
    "detailLimit",
    "language",
    "grammarId",
];
const ERROR_CODES: [&str; 3] = ["bad_request", "lexicon_unavailable", "internal"];
/// Most words one proposals request carries; a server bound, not a request field.
pub const MAX_WORDS: usize = 500;
/// Most (analysis word, class) syntheses one word's proposal tries; the rest are counted in `classesNotTried`.
const MAX_WILDCARD_SYNTH: usize = 512;

/// A `stems` request: `words` proposes choices for each word, `word` with `stem` and `class` previews one.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StemsRequest {
    /// Proposals: the unknown words, each in NFC, NFD or a mix, not empty, at most 64 characters, no whitespace; 1 to 500 of them. A single word is a list of one. Not with `word`, `stem` or `class`.
    #[serde(default)]
    pub words: Option<Vec<String>>,
    /// Proposals: most choices per word, at least 1; absent is every choice found, within the deadline.
    #[serde(default)]
    pub limit: Option<usize>,
    /// Preview: the word, with `stem` and `class`.
    #[serde(default)]
    pub word: Option<String>,
    /// The stem to preview, as typed; with `class`, and not without it.
    #[serde(default)]
    pub stem: Option<String>,
    /// The class to preview the stem in: a `class.id` from an earlier answer (`sig_` and 64 hex digits); with `stem`.
    #[serde(default)]
    pub class: Option<String>,
    /// Total wall clock for the whole request, every word of a batch included, in milliseconds, 1 to 10000; absent is 1000.
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    /// Optional open `documentStats` document id whose live class-group counts blend into class ranking when `documentWeight > 0`. Unknown id returns `bad_request` (`reason: "document_unknown"`).
    #[serde(default)]
    pub document_id: Option<String>,
    /// Proposals or preview: compute opt-in per-class distinguishing "looks like" derivations for targeted choices. Default false.
    #[serde(default)]
    pub detail: bool,
    /// Proposals with `detail: true`: only compute `detail` for choices whose `stem` (compared in NFC) is in this list (1 to 50 stems). Exclusive with `detailLimit`.
    #[serde(default)]
    pub detail_stems: Option<Vec<String>>,
    /// Proposals with `detail: true`: how many top choices per word receive `detail`, 1 to 50; absent is 5. Exclusive with `detailStems`.
    #[serde(default)]
    pub detail_limit: Option<usize>,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

impl OpRequest for StemsRequest {
    fn validate(&self) -> Result<(), String> {
        let one_word = |field: &str, text: &str| {
            let chars = text.chars().count();
            if text.is_empty() {
                Err(format!("\"{field}\" must not be empty"))
            } else if chars > MAX_WORD_CHARS || text.chars().any(char::is_whitespace) {
                Err(format!(
                    "\"{field}\" must be one word of at most {MAX_WORD_CHARS} characters, without spaces; it has {chars}"
                ))
            } else {
                Ok(())
            }
        };
        match (&self.words, &self.word, &self.stem, &self.class) {
            (Some(words), None, None, None) => {
                if words.is_empty() || words.len() > MAX_WORDS {
                    return Err(format!(
                        "\"words\" must hold 1 to {MAX_WORDS} words; it has {}",
                        words.len()
                    ));
                }
                for (at, word) in words.iter().enumerate() {
                    one_word(&format!("words[{at}]"), word)?;
                }
                if self.limit == Some(0) {
                    return Err("\"limit\" must be an integer of at least 1; leave it out for every choice found".to_string());
                }
            }
            (Some(_), _, _, _) => {
                return Err(
                    "\"words\" proposes stems and takes no \"word\", \"stem\" or \"class\"; to preview one stem send \"word\", \"stem\" and \"class\" without \"words\""
                        .to_string(),
                )
            }
            (None, None, _, _) => {
                return Err(
                    "send \"words\" (a list, a single word is a list of one) to propose stems, or \"word\" with \"stem\" and \"class\" to preview one"
                        .to_string(),
                )
            }
            (None, Some(word), Some(stem), Some(class)) => {
                one_word("word", word)?;
                one_word("stem", stem)?;
                SignatureId::parse(class).map_err(|reason| format!("\"class\": {reason}"))?;
                if self.limit.is_some() {
                    return Err("\"limit\" belongs to proposals (\"words\"); a preview answers one choice".to_string());
                }
            }
            (None, Some(_), None, None) => {
                return Err(
                    "\"word\" alone is not a request: propose stems with \"words\" (a list of one word for one word), or preview with \"word\", \"stem\" and \"class\""
                        .to_string(),
                )
            }
            (None, Some(_), Some(_), None) => {
                return Err(
                    "\"stem\" needs \"class\": name the class to preview it in (a `class.id` from a `stems` answer for this word)"
                        .to_string(),
                )
            }
            (None, Some(_), None, Some(_)) => {
                return Err("\"class\" needs \"stem\": name the stem to preview".to_string())
            }
        }
        if let Some(doc_id) = &self.document_id {
            super::document_stats::validate_document_id(doc_id)?;
        }
        if !self.detail && (self.detail_stems.is_some() || self.detail_limit.is_some()) {
            return Err("\"detailStems\" and \"detailLimit\" require \"detail\": true".to_string());
        }
        if self.word.is_some() && (self.detail_stems.is_some() || self.detail_limit.is_some()) {
            return Err(
                "\"detailStems\" and \"detailLimit\" belong to proposals (\"words\")".to_string(),
            );
        }
        if self.detail_stems.is_some() && self.detail_limit.is_some() {
            return Err("send at most one of \"detailStems\" and \"detailLimit\"".to_string());
        }
        if let Some(stems) = &self.detail_stems {
            if stems.is_empty() || stems.len() > MAX_DETAIL_STEMS {
                return Err(format!(
                    "\"detailStems\" must hold 1 to {MAX_DETAIL_STEMS} stems; it has {}",
                    stems.len()
                ));
            }
            for (at, stem) in stems.iter().enumerate() {
                one_word(&format!("detailStems[{at}]"), stem)?;
            }
        }
        if let Some(limit) = self.detail_limit {
            if limit == 0 || limit > MAX_DETAIL_LIMIT {
                return Err(format!(
                    "\"detailLimit\" must be an integer from 1 to {MAX_DETAIL_LIMIT}"
                ));
            }
        }
        match self.timeout_ms {
            Some(n) if !(1..=MAX_TIMEOUT_MS).contains(&n) => Err(format!(
                "\"timeoutMs\" must be an integer from 1 to {MAX_TIMEOUT_MS}"
            )),
            _ => Ok(()),
        }
    }
}

/// What a proposal came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum StemsStatus {
    /// At least one choice.
    Choices,
    /// No choice; `complete` says whether the search finished.
    None,
    /// The grammar already accepts the word, so there is nothing to add; `reason` says so.
    Accepted,
}

/// Why a proposal has no choices when `status` alone does not say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum StemsReason {
    /// The word already parses with the grammar's own or the project's roots, for instance as a homograph or a compound.
    AlreadyParses,
}

/// Display metadata for a non-root morpheme key referenced in `parse.morphemes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct MorphemeDisplayInfo {
    /// Citation or representative surface form of the morpheme (never empty).
    pub form: String,
    /// Authored gloss from the grammar, omitted when absent or empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gloss: Option<String>,
    /// Affix position kind (`"prefix"`, `"suffix"`, `"infix"`, `"circumfix"`, or `"affix"`), omitted when unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

/// The parse a stem yields, in surface order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct StemParse {
    /// The morphemes of the reading: each affix by its morpheme id, the added stem as written.
    pub morphemes: Vec<String>,
    /// The position of the added stem in `morphemes`; absent when the parser names none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root_index: Option<u32>,
}

/// One way to store the word: a stem, the classes that fit it, best first, and the parse the word gets with the best of them.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct StemChoice {
    /// The stem, in NFC.
    pub stem: String,
    /// The classes under which the word parses with this stem, best first by the row score (see `stems_rank`: morphemes, class size, how root-like the stem looks), as the roots file (`LexiconDocument.signatures`) holds each so the entry can be written as it is. Saving writes one of them; the host picks. Never empty. A proposal stopped early by `limit` may list fewer classes for its stem than a full search finds.
    pub classes: Vec<StemClass>,
    /// The parse with the first class.
    pub parse: StemParse,
    /// Opt-in per-class distinguishing "looks like" derivations, present only on targeted choices when `detail: true` was requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<StemChoiceDetail>,
}

/// A class as the roots file holds it, plus what the grammar knows about its part of speech.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct StemClass {
    #[serde(flatten)]
    pub signature: ClassSignature,
    /// True when the class's part of speech, or one above it, is GOLD ProperNoun in the project. Absent means unknown or not a proper noun.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proper_noun: Option<bool>,
}

/// A class of `inventory.stemClasses`: the class and its static info.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct StemClassEntry {
    #[serde(flatten)]
    pub class: StemClass,
    /// What names the class for a user: its name, the parts of it, and example roots. `stems` answers carry the same object once per class in `classInfo`.
    pub info: ClassInfo,
}

impl StemClass {
    pub(crate) fn new(grammar: &pg_grammar::model::Grammar, signature: ClassSignature) -> Self {
        let proper = signature
            .pos
            .as_ref()
            .is_some_and(|pos| grammar.syn_features.is_proper_noun_pos(&pos.id));
        Self {
            signature,
            proper_noun: proper.then_some(true),
        }
    }
}

/// The answer to `stems`: a proposals batch, or the one preview.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum StemsBody {
    Proposals(StemsBatch),
    Preview(StemsPreview),
}

/// The answer to a preview: the word's answer and the info of its class.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct StemsPreview {
    #[serde(flatten)]
    pub answer: StemsAnswer,
    /// The info of each class a choice names, by `class.id`; `{}` when there are no choices.
    pub class_info: BTreeMap<SignatureId, ClassInfo>,
    /// Display info for each distinct non-root morpheme key appearing in `choices[].parse.morphemes`; `{}` when there are no choices or no non-root morphemes.
    pub morpheme_info: BTreeMap<String, MorphemeDisplayInfo>,
}

/// The answer to proposals: one result per word asked, in input order.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct StemsBatch {
    /// The finished words, a prefix of the request's `words` in the same order. When the request stopped early, `results.len()` is where to resume.
    pub results: Vec<StemsAnswer>,
    /// False when a deadline or cancel ended the request before every word was answered; a word whose own search stopped on a work or memory bound is still a result, with its own `complete`.
    pub complete: bool,
    /// `deadline` or `cancelled` when the request stopped early.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
    /// The info of every class a choice in `results` names, once each, by `class.id`; `{}` when there are no choices.
    pub class_info: BTreeMap<SignatureId, ClassInfo>,
    /// Display info for each distinct non-root morpheme key appearing in `results[].choices[].parse.morphemes`; `{}` when there are no choices or no non-root morphemes.
    pub morpheme_info: BTreeMap<String, MorphemeDisplayInfo>,
}

/// One word's answer: `status` and `choices`, up to `limit` of them for a proposal and at most one for a preview.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct StemsAnswer {
    /// The word in NFC.
    pub word: String,
    /// The form of the word that was searched: as written, or its lowercase when the written form is outside the orthography.
    pub form: CaseForm,
    pub status: StemsStatus,
    /// Why there is nothing to add, when `status` is `accepted`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<StemsReason>,
    /// A proposal: one choice per stem, every one found (at most `limit` when the request names it), best first by the score of its best row, then the class id, then the stem. A preview: the one stem, with the one class, when the word parses with them, else empty.
    pub choices: Vec<StemChoice>,
    /// True when the search finished.
    pub complete: bool,
    /// Why the search stopped early: `deadline`, `cancelled`, `work_limit`, `memory_limit`, `max_choices` or `classes_capped`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
    /// What cut a parse short or the search list: `capped`, `capture_capped`, `timed_out`, `invalid_shape`, `classes_capped`, `stems_unwritable`, `hidden_segments_left_out`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<String>,
    /// With `stopReason` `classes_capped`: how many (analysis word, class) pairs were not tried.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub classes_not_tried: Option<usize>,
}

const CHOICE_FIELDS: [&str; 4] = ["stem", "classes", "parse", "detail"];
const CLASS_FIELDS: [&str; 7] = [
    "id",
    "pos",
    "features",
    "mpr",
    "canonicalEncoding",
    "entryCount",
    "properNoun",
];
const CLASS_INFO_FIELDS: [&str; 5] = [
    "name",
    "parts",
    "abbreviation",
    "description",
    "sampleRoots",
];
const DETAIL_FIELDS: [&str; 3] = ["complete", "stopReason", "byClass"];
const DETAIL_FORM_FIELDS: [&str; 2] = ["morphemes", "surface"];
const MORPHEME_INFO_FIELDS: [&str; 3] = ["form", "gloss", "kind"];
const PARSE_FIELDS: [&str; 2] = ["morphemes", "rootIndex"];

/// The `interfaces.serveOps.stems` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "serveOnly": true,
        "request": REQUEST_FIELDS,
        "batch": "results",
        "statuses": ["choices", "none", "accepted"],
        "reasons": ["already_parses", "document_unknown", "document_wrong_grammar"],
        "choice": {
            "fields": CHOICE_FIELDS,
            "class": CLASS_FIELDS,
            "parse": PARSE_FIELDS,
            "detail": {"fields": DETAIL_FIELDS, "form": DETAIL_FORM_FIELDS},
        },
        "classInfo": {"keyedBy": "classes[].id, byte for byte", "fields": CLASS_INFO_FIELDS},
        "morphemeInfo": {"keyedBy": "parse.morphemes[] (non-root), byte for byte", "fields": MORPHEME_INFO_FIELDS},
        "errors": ERROR_CODES,
        "stopReasons": StopReason::codes(&[
            StopReason::Deadline,
            StopReason::Cancelled,
            StopReason::WorkLimit,
            StopReason::MemoryLimit,
            StopReason::MaxChoices,
            StopReason::ClassesCapped,
        ]),
        "limits": {
            "words": MAX_WORDS,
            "timeoutMs": MAX_TIMEOUT_MS,
            "wordChars": MAX_WORD_CHARS,
            "wildcardSynthesis": MAX_WILDCARD_SYNTH,
            "detailLimit": MAX_DETAIL_LIMIT,
            "detailStems": MAX_DETAIL_STEMS,
            "detailForms": MAX_DISTINGUISHING_FORMS,
        },
        "defaults": {"timeoutMs": DEFAULT_TIMEOUT_MS, "detailLimit": DEFAULT_DETAIL_LIMIT},
    })
}

/// One request's clock, cancel and notes.
pub(super) struct Run<'a> {
    pub(super) bounds: &'a Bounds,
    started: Instant,
    timeout: Duration,
    pub(super) stop: Option<StopReason>,
    limits: Vec<String>,
}

impl Run<'_> {
    pub(super) fn remaining(&self) -> Duration {
        self.timeout.saturating_sub(self.started.elapsed())
    }

    /// Latches why the request must stop now, if it must.
    pub(super) fn stop_now(&mut self) -> bool {
        if self.stop.is_none() {
            if self.bounds.is_cancelled() {
                self.stop = Some(StopReason::Cancelled);
            } else if self.remaining().is_zero() {
                self.stop = Some(StopReason::Deadline);
            }
        }
        self.stop.is_some()
    }

    /// Why the whole request is over, if it is: a cancel, or the request's clock. A word's own bound running out is not this.
    pub(super) fn request_ended(&self) -> Option<StopReason> {
        if self.bounds.is_cancelled() {
            Some(StopReason::Cancelled)
        } else if self.remaining().is_zero() {
            Some(StopReason::Deadline)
        } else {
            None
        }
    }

    fn note(&mut self, limit: String) {
        if !self.limits.contains(&limit) {
            self.limits.push(limit);
        }
    }

    /// One parse under the request's bounds and remaining clock; `None` when the request must stop.
    fn parse(
        &mut self,
        morpher: &Morpher,
        word: &str,
        opts: &ParseOptions,
        settle: Option<(usize, &dyn SettleRank)>,
    ) -> Option<ParseOutcome> {
        if self.stop_now() {
            return None;
        }
        let bounds = self.bounds.within(self.remaining());
        let budget = morpher.bounded_word_budget(&bounds.run_bounds());
        let mut run = ParseRun::default().budget(&budget);
        if let Some((count, rank)) = settle {
            run = run.settle(count, rank);
        }
        let (outcome, _) = morpher.parse_word_run(word, opts, &run);
        if budget.cancelled() {
            self.stop = Some(StopReason::Cancelled);
            return None;
        }
        if outcome.timed_out && self.remaining().is_zero() {
            self.stop = Some(StopReason::Deadline);
            return None;
        }
        let capped = outcome.capped || outcome.capture_capped;
        if capped {
            self.note(limit_code(pg_analyzer::LimitReason::Capped));
        }
        if outcome.capture_capped {
            self.note(limit_code(pg_analyzer::LimitReason::CaptureCapped));
        }
        if outcome.timed_out {
            self.note(limit_code(pg_analyzer::LimitReason::TimedOut));
        }
        if outcome.timed_out || outcome.word_mem_capped || capped {
            self.stop.get_or_insert(StopReason::of_budget(
                false,
                outcome.timed_out,
                outcome.word_mem_capped,
            ));
        }
        Some(outcome)
    }
}

struct ParsedStem {
    parse: StemParse,
    /// `(authored_key, grammar_morpheme_id)` for each non-root slot in `parse.morphemes`.
    non_root: Vec<(String, u32)>,
}

/// The reading as the wire writes it: each affix by its authored morpheme key; the stem is the root. Returns an error for a morpheme with no key.
fn stem_parse(
    grammar: &pg_grammar::model::Grammar,
    stem: &str,
    analysis: &WordAnalysis,
) -> Result<ParsedStem, ErrorBody> {
    let root_index = u32::try_from(analysis.root_morpheme_index).ok();
    let mut morphemes: Vec<String> = Vec::with_capacity(analysis.morpheme_ids.len());
    let mut non_root: Vec<(String, u32)> = Vec::new();
    for (at, &id) in analysis.morpheme_ids.iter().enumerate() {
        // The added stem is the reading's root, whatever morpheme id the engine gave the preview root.
        if root_index == Some(at as u32) {
            morphemes.push(stem.nfc().collect());
            continue;
        }
        match grammar.morphemes.get(id as usize) {
            Some(morpheme) if !morpheme.xml_key.is_empty() => {
                non_root.push((morpheme.xml_key.clone(), id));
                morphemes.push(morpheme.xml_key.clone());
            }
            Some(_) => {
                return Err(ErrorBody::new(
                    ErrorCode::Internal,
                    format!("morpheme {id} of this grammar has no authored key, so the reading of {stem:?} cannot name it"),
                ))
            }
            None => morphemes.push(stem.to_string()),
        }
    }
    Ok(ParsedStem {
        parse: StemParse {
            morphemes,
            root_index,
        },
        non_root,
    })
}

/// The preview root a reading used, if it used one.
fn used_preview_root(analysis: &WordAnalysis) -> Option<(SignatureId, &pg_parse::SuppliedRoot)> {
    analysis
        .morpheme_roots
        .iter()
        .flatten()
        .chain(analysis.supplied_root.iter())
        .find_map(|root| preview_root(root).map(|(_, id)| (id, root)))
}

/// The stem and class of the one preview root a reading uses; a reading of two different preview roots is no one stem's.
fn preview_choice(analysis: &WordAnalysis) -> Option<(String, SignatureId)> {
    let mut roots: Vec<(String, SignatureId)> = Vec::new();
    for root in analysis
        .morpheme_roots
        .iter()
        .flatten()
        .chain(analysis.supplied_root.iter())
        .filter_map(preview_root)
    {
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    (roots.len() == 1).then(|| roots.remove(0))
}

/// The word as the parser takes it: NFD, as written, or its lowercase when the written form is outside the orthography.
fn searched_form(run: &mut Run<'_>, morpher: &Morpher, word: &str) -> (String, CaseForm) {
    let lower: String = word.to_lowercase();
    if lower == word {
        return (word.to_string(), CaseForm::Written);
    }
    // The shape check is the parse's own first step, so one cheap probe tells which form the orthography holds.
    match run.parse(morpher, word, &ParseOptions::default(), None) {
        Some(outcome) if outcome.invalid_shape => (lower, CaseForm::Lowercase),
        _ => (word.to_string(), CaseForm::Written),
    }
}

/// Whether the orthography can write the stem: the preview takes it as NFD text.
fn writable(grammar: &pg_grammar::model::Grammar, stem: &str) -> bool {
    let nfd: String = stem.nfd().collect();
    pg_lexicon::validate_shape(grammar, &nfd).is_ok()
}

/// A stem in one class, before the classes of a stem are gathered.
struct Ranked {
    stem: String,
    class: StemClass,
    parse: StemParse,
    non_root: Vec<(String, u32)>,
}

/// A reading's stem and class: a wildcard root's stem and class, or an authored lexical pattern's guess in the exact class of the pattern's entry when the catalog holds that class. A guess from a pattern whose class the catalog lacks gives none: every wildcard of its part of speech covers the stem.
fn stem_and_class<'a>(
    grammar: &pg_grammar::model::Grammar,
    lexicon: &'a pg_lexicon::SuppliedLexiconRuntime,
    analysis: &WordAnalysis,
) -> Option<(String, &'a ClassSignature)> {
    if let Some((id, root)) = used_preview_root(analysis) {
        let class = lexicon.catalog().resolved(&id)?;
        return Some((root.lexical_spelling.clone(), &class.signature));
    }
    let text = analysis
        .guessed_string
        .as_deref()
        .filter(|t| !t.is_empty())?;
    let pattern = analysis.guessed_pattern?;
    let entry = grammar
        .entries
        .iter()
        .find(|entry| entry.morpheme.0 == pattern.morpheme_id)?;
    let class = lexicon.catalog().exact_for_pattern_entry(grammar, entry)?;
    Some((text.to_string(), class))
}

fn propose(
    grammar: &pg_grammar::model::Grammar,
    lexicon: &SuppliedLexiconRuntime,
    run: &mut Run<'_>,
    (word, form): (&str, CaseForm),
    limit: Option<usize>,
    (morpher, ranker): (&Morpher, &StemRanker),
) -> Result<(StemsAnswer, Vec<(String, u32)>), ErrorBody> {
    let answer = |run: &Run<'_>,
                  status,
                  reason: Option<StemsReason>,
                  choices,
                  more: bool,
                  not_tried: usize| StemsAnswer {
        word: word.nfc().collect(),
        form,
        status,
        reason,
        choices,
        complete: run.stop.is_none() && !more,
        stop_reason: run.stop.or(more.then_some(StopReason::MaxChoices)),
        limits: run.limits.clone(),
        classes_not_tried: (not_tried > 0).then_some(not_tried),
    };
    let guess = ParseOptions::default().with_guess_root(true);
    let rank = ranker.for_word(word);
    let settle = Some((limit.unwrap_or(0), &rank as &dyn SettleRank));
    let Some(outcome) = run.parse(morpher, word, &guess, settle) else {
        return Ok((
            answer(run, StemsStatus::None, None, Vec::new(), false, 0),
            Vec::new(),
        ));
    };
    if !outcome.structured.is_empty() && !outcome.guessed {
        return Ok((
            answer(
                run,
                StemsStatus::Accepted,
                Some(StemsReason::AlreadyParses),
                Vec::new(),
                false,
                0,
            ),
            Vec::new(),
        ));
    }
    if outcome.invalid_shape {
        run.note(limit_code(pg_analyzer::LimitReason::InvalidShape));
    }
    if outcome.wildcard.unwritable > 0 {
        run.note("stems_unwritable".to_string());
    }
    if outcome.wildcard.hidden_left_out {
        run.note("hidden_segments_left_out".to_string());
    }
    let not_tried = outcome.wildcard.not_tried;
    if not_tried > 0 {
        run.note("classes_capped".to_string());
    }
    // One choice per stem and class: the reading with the fewest morphemes.
    let mut best: HashMap<(String, SignatureId), Ranked> = HashMap::new();
    for analysis in &outcome.structured {
        let Some((stem, class)) = stem_and_class(grammar, lexicon, analysis) else {
            continue;
        };
        if !writable(grammar, &stem) {
            continue;
        }
        let parsed = stem_parse(grammar, &stem, analysis)?;
        let key = (stem.clone(), class.id.clone());
        if best
            .get(&key)
            .is_some_and(|kept| kept.parse.morphemes.len() <= parsed.parse.morphemes.len())
        {
            continue;
        }
        best.insert(
            key,
            Ranked {
                stem: stem.nfc().collect(),
                class: StemClass::new(grammar, class.clone()),
                parse: parsed.parse,
                non_root: parsed.non_root,
            },
        );
    }
    // One choice per stem: its classes ranked best first by one weighted score (`stems_rank`), the parse of the best. The whole word as the stem is just a stem whose classes are those that parse it whole (#1256). `best` already holds one entry per (stem, class), so two patterns offering the same pair were merged.
    let rank_of = |pair: &Ranked| {
        rank.row_score(
            &pair.stem,
            pair.class.signature.id.as_str(),
            pair.parse.morphemes.len(),
        )
    };
    let mut pairs: Vec<(f64, Ranked)> = best
        .into_values()
        .map(|pair| (rank_of(&pair), pair))
        .collect();
    pairs.sort_by(|(a_score, a), (b_score, b)| {
        a_score
            .total_cmp(b_score)
            .then(a.class.signature.id.cmp(&b.class.signature.id))
            .then(a.stem.cmp(&b.stem))
    });
    let mut choices: Vec<StemChoice> = Vec::new();
    let mut choice_non_root: Vec<Vec<(String, u32)>> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for (_, pair) in pairs {
        match at.get(&pair.stem) {
            Some(&index) => choices[index].classes.push(pair.class),
            None => {
                at.insert(pair.stem.clone(), choices.len());
                choices.push(StemChoice {
                    stem: pair.stem,
                    classes: vec![pair.class],
                    parse: pair.parse,
                    detail: None,
                });
                choice_non_root.push(pair.non_root);
            }
        }
    }
    let unoffered = limit.is_some_and(|limit| choices.len() > limit);
    if let Some(limit) = limit {
        choices.truncate(limit);
        choice_non_root.truncate(limit);
    }
    // One stopReason per word: a parse bound first, then the cap, then `max_choices` (the cap still shows in `limits` and `classesNotTried`).
    if not_tried > 0 {
        run.stop.get_or_insert(StopReason::ClassesCapped);
    }
    let more = unoffered || outcome.wildcard.settled_early;
    let status = if choices.is_empty() {
        StemsStatus::None
    } else {
        StemsStatus::Choices
    };
    let used_morphemes = choice_non_root.into_iter().flatten().collect();
    Ok((
        answer(run, status, None, choices, more, not_tried),
        used_morphemes,
    ))
}

fn lexicon_error(error: pg_lexicon::StructuredError) -> ErrorBody {
    ErrorBody::new(
        ErrorCode::LexiconUnavailable,
        format!(
            "this grammar cannot hold added stems ({}: {})",
            error.code, error.message
        ),
    )
}

/// The preview overlay is built from candidates this op already checked, so a failure is the engine's, not the request's.
fn preview_error(error: pg_lexicon::StructuredError) -> ErrorBody {
    ErrorBody::new(
        ErrorCode::Internal,
        format!(
            "the stem preview could not be built ({}: {})",
            error.code, error.message
        ),
    )
}

fn preview(
    grammar: &pg_grammar::model::Grammar,
    lexicon: &SuppliedLexiconRuntime,
    run: &mut Run<'_>,
    word: &str,
    form: CaseForm,
    stem: &str,
    class: &str,
) -> Result<(StemsAnswer, Vec<(String, u32)>), ErrorBody> {
    let id = SignatureId::parse(class).expect("validated with the request");
    let Some(resolved) = lexicon.catalog().resolved(&id) else {
        return Err(ErrorBody::new(
            ErrorCode::BadRequest,
            format!(
                "\"class\" {class:?} is not a class of this grammar; take a `class.id` from a `stems` answer for this word"
            ),
        )
        .with_field("class", class));
    };
    let stem: String = stem.nfd().collect();
    let answer = |run: &Run<'_>, parse: Option<StemParse>| StemsAnswer {
        word: word.nfc().collect(),
        form,
        reason: None,
        status: if parse.is_some() {
            StemsStatus::Choices
        } else {
            StemsStatus::None
        },
        choices: parse
            .into_iter()
            .map(|parse| StemChoice {
                stem: stem.nfc().collect(),
                classes: vec![StemClass::new(grammar, resolved.signature.clone())],
                parse,
                detail: None,
            })
            .collect(),
        complete: run.stop.is_none(),
        stop_reason: run.stop,
        limits: run.limits.clone(),
        classes_not_tried: None,
    };
    if stem.is_empty() || pg_lexicon::validate_shape(grammar, &stem).is_err() {
        // A stem the orthography cannot write is a stem that does not parse the word, not a broken request.
        run.note(limit_code(pg_analyzer::LimitReason::InvalidShape));
        return Ok((answer(run, None), Vec::new()));
    }
    if run.stop_now() {
        return Ok((answer(run, None), Vec::new()));
    }
    let candidate = PreviewCandidate {
        stem: &stem,
        signatures: std::slice::from_ref(&id),
    };
    let morpher = lexicon
        .preview_morpher(&[candidate])
        .map_err(preview_error)?;
    let Some(outcome) = run.parse(&morpher, word, &ParseOptions::default(), None) else {
        return Ok((answer(run, None), Vec::new()));
    };
    let best = outcome
        .structured
        .iter()
        .filter(|analysis| {
            preview_choice(analysis).is_some_and(|(s, used)| s == stem && used == id)
        })
        .map(|analysis| stem_parse(grammar, &stem, analysis))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .min_by_key(|parsed| parsed.parse.morphemes.len());
    let (parse, non_root) = match best {
        Some(parsed) => (Some(parsed.parse), parsed.non_root),
        None => (None, Vec::new()),
    };
    Ok((answer(run, parse), non_root))
}

/// Answers one `stems` request for grammar slot `slot_idx`.
pub(crate) fn run_slot(
    session: &Session,
    slot_idx: usize,
    request: &StemsRequest,
    bounds: &Bounds,
) -> Result<StemsBody, ErrorBody> {
    let doc_weight = crate::suggest_weights::Weights::Shipped
        .for_language(session.check_language_of(slot_idx))
        .frequency
        .document_weight;
    run_slot_with_document_weight(session, slot_idx, request, bounds, doc_weight)
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn run_with_document_weight(
    session: &Session,
    request: &StemsRequest,
    bounds: &Bounds,
    doc_weight: f64,
) -> Result<StemsBody, ErrorBody> {
    run_slot_with_document_weight(session, 0, request, bounds, doc_weight)
}

fn run_slot_with_document_weight(
    session: &Session,
    slot_idx: usize,
    request: &StemsRequest,
    bounds: &Bounds,
    doc_weight: f64,
) -> Result<StemsBody, ErrorBody> {
    let grammar = session.grammar_of(slot_idx);
    let doc_probs = match &request.document_id {
        Some(doc_id) => {
            let mut docs = session
                .documents()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            docs.class_probabilities(doc_id, session, slot_idx, doc_weight > 0.0)
                .map_err(|e| match &e {
                    crate::morpheme_stats::LiveError::WrongGrammar { owner_slot, .. } => {
                        let gid = session.grammar_id_of(*owner_slot).to_string();
                        super::document_stats::rank_document_error("stems", e)
                            .with_field("grammarId", gid)
                    }
                    _ => super::document_stats::rank_document_error("stems", e),
                })?
        }
        None => None,
    };
    let started = Instant::now();
    let timeout = Duration::from_millis(request.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS));
    let new_run = || Run {
        bounds,
        started,
        timeout,
        stop: None,
        limits: Vec::new(),
    };
    // A grammar that cannot hold a lexicon is refused before any parse is spent on it.
    let lexicon = session.lexicon_of(slot_idx).map_err(lexicon_error)?;
    let morpher = session.parse_view_of(slot_idx).morpher;
    if let (Some(word), Some(stem), Some(class)) = (&request.word, &request.stem, &request.class) {
        let mut run = new_run();
        let nfd: String = word.nfd().collect();
        let (word, form) = searched_form(&mut run, &morpher, &nfd);
        let (mut answer, mut used_morphemes) =
            preview(grammar, lexicon, &mut run, &word, form, stem, class)?;
        if request.detail && !answer.choices.is_empty() && run.request_ended().is_none() {
            stems_detail::populate_detail(
                grammar,
                lexicon,
                &morpher,
                &mut run,
                &mut answer.choices,
                DetailTarget::Top(1),
                &mut used_morphemes,
            );
            if let Some(ended) = run.stop {
                answer.complete = false;
                answer.stop_reason.get_or_insert(ended);
            }
        }
        let class_info = class_info_of(lexicon, std::slice::from_ref(&answer));
        let morpheme_info = morpheme_info_of(grammar, used_morphemes);
        return Ok(StemsBody::Preview(StemsPreview {
            answer,
            class_info,
            morpheme_info,
        }));
    }
    let words = request.words.as_deref().unwrap_or_default();
    let limit = request.limit;
    // One wildcard parser per lexicon revision serves every word of every request: the runtime builds it once and holds it (a compiled artifact, not a memo). `limit` is a per-parse option, not part of the parser.
    let wildcards = lexicon
        .wildcard_morpher(MAX_WILDCARD_SYNTH)
        .map_err(lexicon_error)?;
    let ranker = StemRanker::new(lexicon, doc_probs.as_ref(), doc_weight);
    let mut results = Vec::with_capacity(words.len());
    let mut used_morphemes: Vec<(String, u32)> = Vec::new();
    let mut stop = None;
    for text in words {
        let mut run = new_run();
        // A deadline never leaves the batch empty: word 0 always answers, so resuming at `results.len()` makes progress.
        let first = results.is_empty();
        match run.request_ended() {
            Some(StopReason::Deadline) if first => {}
            Some(ended) => {
                stop = Some(ended);
                break;
            }
            None => {}
        }
        let nfd: String = text.nfd().collect();
        let (word, form) = searched_form(&mut run, &morpher, &nfd);
        let (mut answer, mut answer_morphemes) = propose(
            grammar,
            lexicon,
            &mut run,
            (&word, form),
            limit,
            (&wildcards, &ranker),
        )?;
        if request.detail && !answer.choices.is_empty() && run.request_ended().is_none() {
            let detail_target = match request.detail_stems.as_deref() {
                Some(stems) => DetailTarget::Stems(stems),
                None => DetailTarget::Top(request.detail_limit.unwrap_or(DEFAULT_DETAIL_LIMIT)),
            };
            stems_detail::populate_detail(
                grammar,
                lexicon,
                &morpher,
                &mut run,
                &mut answer.choices,
                detail_target,
                &mut answer_morphemes,
            );
        }
        // A word cut short by the request's own deadline or a cancel is not finished: the client resumes at it.
        if matches!(run.stop, Some(StopReason::Deadline | StopReason::Cancelled)) {
            match run.request_ended() {
                Some(StopReason::Deadline) if first => {
                    results.push(answer);
                    used_morphemes.extend(answer_morphemes);
                    stop = Some(StopReason::Deadline);
                    break;
                }
                Some(ended) => {
                    stop = Some(ended);
                    break;
                }
                None => {}
            }
        }
        results.push(answer);
        used_morphemes.extend(answer_morphemes);
    }
    let class_info = class_info_of(lexicon, &results);
    let morpheme_info = morpheme_info_of(grammar, used_morphemes);
    Ok(StemsBody::Proposals(StemsBatch {
        results,
        complete: stop.is_none(),
        stop_reason: stop,
        class_info,
        morpheme_info,
    }))
}

/// The info of each distinct class the answers' choices name, once each: the runtime's table for the current revision, cut to the classes used.
fn class_info_of(
    lexicon: &SuppliedLexiconRuntime,
    answers: &[StemsAnswer],
) -> BTreeMap<SignatureId, ClassInfo> {
    let infos = lexicon.class_infos();
    let mut used = BTreeMap::new();
    for class in answers
        .iter()
        .flat_map(|answer| &answer.choices)
        .flat_map(|choice| &choice.classes)
    {
        let id = &class.signature.id;
        if let Some(info) = infos.get(id) {
            used.entry(id.clone()).or_insert_with(|| info.clone());
        }
    }
    used
}

/// Display metadata for each distinct non-root morpheme key referenced in the returned choices, once each.
fn morpheme_info_of(
    grammar: &pg_grammar::model::Grammar,
    used: Vec<(String, u32)>,
) -> BTreeMap<String, MorphemeDisplayInfo> {
    let mut pending: HashMap<u32, String> = HashMap::new();
    for (key, id) in used {
        pending.entry(id).or_insert(key);
    }
    if pending.is_empty() {
        return BTreeMap::new();
    }
    let mut info = BTreeMap::new();
    for rule in &grammar.mrules {
        if pending.is_empty() {
            break;
        }
        let Some(mid) = rule.morpheme() else {
            continue;
        };
        if let Some(key) = pending.remove(&mid.0) {
            info.insert(
                key.clone(),
                display_info_for_rule(grammar, &key, mid.0, rule),
            );
        }
    }
    if !pending.is_empty() {
        for entry in &grammar.entries {
            if pending.is_empty() {
                break;
            }
            if let Some(key) = pending.remove(&entry.morpheme.0) {
                info.insert(
                    key.clone(),
                    display_info_for_entry(grammar, &key, entry.morpheme.0, entry),
                );
            }
        }
    }
    for (id, key) in pending {
        info.insert(key.clone(), display_info_fallback(grammar, &key, id));
    }
    info
}

fn morpheme_parts(
    grammar: &pg_grammar::model::Grammar,
    id: u32,
) -> (Option<String>, Option<String>) {
    let m = &grammar.morphemes[id as usize];
    let trim_nfc = |s: &Option<String>| {
        s.as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(|v| v.nfc().collect::<String>())
    };
    (trim_nfc(&m.gloss), trim_nfc(&m.morph_id))
}

fn display_info_for_rule(
    grammar: &pg_grammar::model::Grammar,
    key: &str,
    id: u32,
    rule: &pg_grammar::model::MorphRuleDef,
) -> MorphemeDisplayInfo {
    let (gloss, morph_id) = morpheme_parts(grammar, id);
    let (allo_form, allo_kind) = rule
        .affix_allomorphs()
        .map(|allos| affix_rule_display(grammar, allos))
        .unwrap_or((None, None));
    let rule_name = rule
        .authored_name()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| name.nfc().collect::<String>());
    let form = allo_form
        .or(rule_name)
        .or(morph_id)
        .or_else(|| gloss.clone())
        .unwrap_or_else(|| key.nfc().collect());
    MorphemeDisplayInfo {
        form,
        gloss,
        kind: allo_kind.map(str::to_string),
    }
}

fn display_info_for_entry(
    grammar: &pg_grammar::model::Grammar,
    key: &str,
    id: u32,
    entry: &pg_grammar::model::LexEntryDef,
) -> MorphemeDisplayInfo {
    let (gloss, morph_id) = morpheme_parts(grammar, id);
    let entry_form = entry.allomorphs.iter().find_map(|allo| {
        source_form_text_of(grammar, allo.id).or_else(|| {
            let t = allo.shape.text.trim();
            (!t.is_empty()).then(|| t.nfc().collect())
        })
    });
    let form = entry_form
        .or(morph_id)
        .or_else(|| gloss.clone())
        .unwrap_or_else(|| key.nfc().collect());
    MorphemeDisplayInfo {
        form,
        gloss,
        kind: None,
    }
}

fn display_info_fallback(
    grammar: &pg_grammar::model::Grammar,
    key: &str,
    id: u32,
) -> MorphemeDisplayInfo {
    let (gloss, morph_id) = morpheme_parts(grammar, id);
    let form = morph_id
        .or_else(|| gloss.clone())
        .unwrap_or_else(|| key.nfc().collect());
    MorphemeDisplayInfo {
        form,
        gloss,
        kind: None,
    }
}

pub(super) fn source_form_text_of(
    grammar: &pg_grammar::model::Grammar,
    allo_id: pg_grammar::model::AllomorphId,
) -> Option<String> {
    let source = grammar.allomorph_sources.get(allo_id.0 as usize)?;
    let texts: Vec<String> = source
        .form_texts
        .iter()
        .flatten()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.nfc().collect())
        .collect();
    (!texts.is_empty()).then(|| texts.join(" ... "))
}

fn affix_rule_display(
    grammar: &pg_grammar::model::Grammar,
    allos: &[pg_grammar::model::AffixAllomorphDef],
) -> (Option<String>, Option<&'static str>) {
    let mut fallback_kind = None;
    for allo in allos {
        let (form, kind) = affix_allomorph_display(grammar, allo);
        if fallback_kind.is_none() {
            fallback_kind = kind;
        }
        if form.is_some() {
            return (form, kind);
        }
    }
    (None, fallback_kind.or(Some("affix")))
}

pub(crate) fn affix_allomorph_display(
    grammar: &pg_grammar::model::Grammar,
    allo: &pg_grammar::model::AffixAllomorphDef,
) -> (Option<String>, Option<&'static str>) {
    let (rhs_form, rhs_kind) = affix_rhs_display(grammar, &allo.rhs);
    if let Some(source) = grammar.allomorph_sources.get(allo.id.0 as usize) {
        let texts: Vec<String> = source
            .form_texts
            .iter()
            .flatten()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| s.nfc().collect())
            .collect();
        if !texts.is_empty() {
            let form = texts.join(" ... ");
            let kind = if texts.len() >= 2 {
                Some("circumfix")
            } else {
                rhs_kind
                    .filter(|&k| k != "affix")
                    .or_else(|| {
                        if matches!(
                            source.placement,
                            pg_grammar::model::SourceMorphPlacement::InsertBeforeLast
                        ) {
                            Some("infix")
                        } else {
                            kind_from_formatted_text(&texts[0]).or(rhs_kind)
                        }
                    })
                    .or(Some("affix"))
            };
            return (Some(form), kind);
        }
    }
    (rhs_form, rhs_kind.or(Some("affix")))
}

fn kind_from_formatted_text(text: &str) -> Option<&'static str> {
    let starts = text.starts_with('-');
    let ends = text.ends_with('-');
    match (starts, ends) {
        (false, true) if text.len() > 1 => Some("prefix"),
        (true, false) if text.len() > 1 => Some("suffix"),
        (true, true) if text.len() > 2 => Some("infix"),
        _ => None,
    }
}

fn affix_rhs_display(
    grammar: &pg_grammar::model::Grammar,
    rhs: &[pg_grammar::model::OutputAction],
) -> (Option<String>, Option<&'static str>) {
    use pg_grammar::model::OutputAction;
    let first_stem = rhs
        .iter()
        .position(|a| matches!(a, OutputAction::Copy(_) | OutputAction::Modify(_, _)));
    let last_stem = rhs
        .iter()
        .rposition(|a| matches!(a, OutputAction::Copy(_) | OutputAction::Modify(_, _)));

    let (Some(first), Some(last)) = (first_stem, last_stem) else {
        let mut unanchored = String::new();
        for action in rhs {
            if let OutputAction::InsertSegments { table, shape } = action {
                push_inserted_segments(grammar, *table, shape, &mut unanchored);
            }
        }
        return (
            (!unanchored.is_empty()).then_some(unanchored),
            Some("affix"),
        );
    };

    let mut prefix = String::new();
    let mut infix = String::new();
    let mut suffix = String::new();
    for (index, action) in rhs.iter().enumerate() {
        if let OutputAction::InsertSegments { table, shape } = action {
            let target = if index < first {
                &mut prefix
            } else if index > last {
                &mut suffix
            } else {
                &mut infix
            };
            push_inserted_segments(grammar, *table, shape, target);
        }
    }

    match (!prefix.is_empty(), !infix.is_empty(), !suffix.is_empty()) {
        (true, false, false) => (Some(format!("{prefix}-")), Some("prefix")),
        (false, false, true) => (Some(format!("-{suffix}")), Some("suffix")),
        (false, true, false) => (Some(format!("-{infix}-")), Some("infix")),
        (true, false, true) => (Some(format!("{prefix}- ... -{suffix}")), Some("circumfix")),
        (false, false, false) => (None, Some("affix")),
        _ => {
            let parts: Vec<String> = [
                (!prefix.is_empty()).then(|| format!("{prefix}-")),
                (!infix.is_empty()).then(|| format!("-{infix}-")),
                (!suffix.is_empty()).then(|| format!("-{suffix}")),
            ]
            .into_iter()
            .flatten()
            .collect();
            (Some(parts.join(" ... ")), Some("affix"))
        }
    }
}

fn push_inserted_segments(
    grammar: &pg_grammar::model::Grammar,
    table: pg_grammar::model::TableId,
    shape: &pg_grammar::model::SegmentedText,
    out: &mut String,
) {
    let nfd: String = shape.text.nfd().collect();
    if let Some(table_ref) = grammar.char_tables.get(table.0 as usize) {
        if let Some(spans) =
            pg_rules::pattern_match::segment_byte_spans(table_ref, &shape.shape, &nfd)
        {
            let segs: String = spans.into_iter().map(|(s, e)| &nfd[s..e]).collect();
            out.extend(segs.nfc());
            return;
        }
    }
    if !shape.shape.is_empty() {
        out.extend(shape.text.trim().nfc());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn describe_lists_the_request_fields_the_schema_has() {
        super::super::tests_support::assert_request_fields::<super::StemsRequest>(
            &super::REQUEST_FIELDS,
        );
    }

    #[test]
    fn document_class_counts_reorder_tied_classes_when_document_weight_is_positive() {
        use pg_parse::EngineConfig;
        use serde_json::json;

        use crate::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};

        let xml = include_str!("../../tests/data/stems-guess.xml");
        let grammar = std::sync::Arc::new(pg_grammar::load(xml).unwrap());
        let session = Session::open(
            grammar,
            GrammarSource {
                semantic_hash: "ab".repeat(32),
                writing_system_digest: None,
            },
            EngineConfig::cli().with_work_cap(5_000_000),
            LoadReport::default(),
        );
        let cancel = CancelToken::new();
        let bounds = crate::bounds::Bounds::unbounded(&cancel);
        let req_plain: super::StemsRequest =
            serde_json::from_value(json!({"words": ["da"]})).unwrap();
        let classes_of = |body: super::StemsBody| -> Vec<String> {
            let super::StemsBody::Proposals(batch) = body else {
                panic!("expected proposals");
            };
            batch.results[0].choices[0]
                .classes
                .iter()
                .map(|c| c.signature.pos.as_ref().unwrap().label.clone())
                .collect()
        };

        let base_classes = classes_of(super::run_slot(&session, 0, &req_plain, &bounds).unwrap());
        assert_eq!(base_classes.len(), 2, "{base_classes:?}");
        let second_pos = base_classes[1].clone();
        let doc_text = if second_pos == "N" { "ga gad" } else { "gd" };

        // Populate open document with words from the second-ranked class, flipping it to rank first when w > 0.
        let ds_req = Request::from_value(json!({
            "id": "ds",
            "op": "documentStats",
            "documentId": "doc1",
            "replace": doc_text,
        }))
        .unwrap();
        crate::handle(
            &session,
            ds_req,
            &CallCtx {
                cancel: &cancel,
                marks: None,
            },
        );

        let req_doc: super::StemsRequest =
            serde_json::from_value(json!({"words": ["da"], "documentId": "doc1"})).unwrap();
        // With w=0.0 (default), class order is unchanged.
        assert_eq!(
            classes_of(super::run_slot(&session, 0, &req_doc, &bounds).unwrap()),
            base_classes
        );
        // With w=1.0, the class observed in the open document ranks first.
        let reordered =
            classes_of(super::run_with_document_weight(&session, &req_doc, &bounds, 1.0).unwrap());
        assert_eq!(reordered[0], second_pos, "{reordered:?}");
    }
}
