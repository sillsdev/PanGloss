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
use pg_parse::{Morpher, ParseOptions, ParseOutcome, ParseRun, WordAnalysis};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;
use web_time::{Duration, Instant};

use super::check::CaseForm;
use super::suggest::{limit_code, DEFAULT_TIMEOUT_MS, MAX_TIMEOUT_MS, MAX_WORD_CHARS};
use crate::bounds::Bounds;
use crate::envelope::{ErrorBody, ErrorCode, OpRequest};
use crate::morpheme_stats::Training;
use crate::session::Session;
use crate::StopReason;

const VERSION: u32 = 1;
const REQUEST_FIELDS: [&str; 6] = ["words", "limit", "word", "stem", "class", "timeoutMs"];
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
    /// The classes under which the word parses with this stem, best first (fewest morphemes, then the class most entries have, then, with counts held, the commonest affixes, then the class id), as the roots file (`LexiconDocument.signatures`) holds each so the entry can be written as it is. Saving writes one of them; the host picks. Never empty. A proposal stopped early by `limit` may list fewer classes for its stem than a full search finds.
    pub classes: Vec<StemClass>,
    /// The parse with the first class.
    pub parse: StemParse,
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
    /// A proposal: one choice per stem, every one found (at most `limit` when the request names it), best first: fewest morphemes, then the most entries in its best class, then (with `morphemeStats` counts held) the affixes the counts say are commonest, then the class id, then the stem. With no counts held the order is the one without that step. A preview: the one stem, with the one class, when the word parses with them, else empty.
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

const CHOICE_FIELDS: [&str; 3] = ["stem", "classes", "parse"];
const CLASS_FIELDS: [&str; 7] = [
    "id",
    "pos",
    "features",
    "mpr",
    "canonicalEncoding",
    "entryCount",
    "properNoun",
];
const CLASS_INFO_FIELDS: [&str; 3] = ["name", "parts", "sampleRoots"];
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
        "reasons": ["already_parses"],
        "choice": {"fields": CHOICE_FIELDS, "class": CLASS_FIELDS, "parse": PARSE_FIELDS},
        "classInfo": {"keyedBy": "classes[].id, byte for byte", "fields": CLASS_INFO_FIELDS},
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
        },
        "defaults": {"timeoutMs": DEFAULT_TIMEOUT_MS},
    })
}

/// One request's clock, cancel and notes.
struct Run<'a> {
    bounds: &'a Bounds,
    started: Instant,
    timeout: Duration,
    stop: Option<StopReason>,
    limits: Vec<String>,
    /// The counts the request holds, one snapshot for all its words.
    training: Option<&'a Training>,
}

impl Run<'_> {
    fn remaining(&self) -> Duration {
        self.timeout.saturating_sub(self.started.elapsed())
    }

    /// Latches why the request must stop now, if it must.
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

    /// Why the whole request is over, if it is: a cancel, or the request's clock. A word's own bound running out is not this.
    fn request_ended(&self) -> Option<StopReason> {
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
    ) -> Option<ParseOutcome> {
        if self.stop_now() {
            return None;
        }
        let bounds = self.bounds.within(self.remaining());
        let budget = morpher.bounded_word_budget(&bounds.run_bounds());
        let run = ParseRun::default().budget(&budget);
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

/// The reading as the wire writes it.
fn stem_parse(session: &Session, stem: &str, analysis: &WordAnalysis) -> StemParse {
    let grammar = session.grammar();
    let mut morphemes: Vec<String> = analysis
        .morpheme_ids
        .iter()
        .map(|&id| match grammar.morphemes.get(id as usize) {
            Some(morpheme) => morpheme.morph_id.clone().unwrap_or_default(),
            None => stem.to_string(),
        })
        .collect();
    let root_index = u32::try_from(analysis.root_morpheme_index).ok();
    // The added stem is the reading's root, whatever morpheme id the engine gave the preview root.
    if let Some(slot) = root_index.and_then(|i| morphemes.get_mut(i as usize)) {
        *slot = stem.nfc().collect();
    }
    StemParse {
        morphemes,
        root_index,
    }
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
    match run.parse(morpher, word, &ParseOptions::default()) {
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
    /// What the held counts say the reading's affixes cost, in cost units; 0 with no counts held.
    affix_cost: u64,
}

/// What `training` says the affixes of `analysis` cost: its morphemes but the root, which the word's own stem stands for. 0 with no counts.
fn affix_cost(training: Option<&Training>, analysis: &WordAnalysis) -> u64 {
    let Some(training) = training else { return 0 };
    let root = usize::try_from(analysis.root_morpheme_index).ok();
    training.reading_cost(
        analysis
            .morpheme_ids
            .iter()
            .enumerate()
            .filter(|&(at, _)| Some(at) != root)
            .map(|(_, &id)| id),
    )
}

/// A reading's stem and class: a wildcard root's stem and class, or an authored lexical pattern's guess in the exact class of the pattern's entry when the catalog holds that class. A guess from a pattern whose class the catalog lacks gives none: every wildcard of its part of speech covers the stem.
fn stem_and_class<'a>(
    session: &Session,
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
    let grammar = session.grammar();
    let pattern = analysis.guessed_pattern?;
    let entry = grammar
        .entries
        .iter()
        .find(|entry| entry.morpheme.0 == pattern.morpheme_id)?;
    let class = lexicon.catalog().exact_for_pattern_entry(grammar, entry)?;
    Some((text.to_string(), class))
}

fn propose(
    session: &Session,
    lexicon: &SuppliedLexiconRuntime,
    run: &mut Run<'_>,
    word: &str,
    form: CaseForm,
    limit: Option<usize>,
    morpher: &Morpher,
) -> Result<StemsAnswer, ErrorBody> {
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
    let guess = ParseOptions::default()
        .with_guess_root(true)
        .with_settle(limit.unwrap_or(0));
    let Some(outcome) = run.parse(morpher, word, &guess) else {
        return Ok(answer(run, StemsStatus::None, None, Vec::new(), false, 0));
    };
    if !outcome.structured.is_empty() && !outcome.guessed {
        return Ok(answer(
            run,
            StemsStatus::Accepted,
            Some(StemsReason::AlreadyParses),
            Vec::new(),
            false,
            0,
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
        let Some((stem, class)) = stem_and_class(session, lexicon, analysis) else {
            continue;
        };
        if !writable(session.grammar(), &stem) {
            continue;
        }
        let parse = stem_parse(session, &stem, analysis);
        let key = (stem.clone(), class.id.clone());
        let affix_cost = affix_cost(run.training, analysis);
        if best.get(&key).is_some_and(|kept| {
            (kept.parse.morphemes.len(), kept.affix_cost) <= (parse.morphemes.len(), affix_cost)
        }) {
            continue;
        }
        best.insert(
            key,
            Ranked {
                stem: stem.nfc().collect(),
                class: StemClass::new(session.grammar(), class.clone()),
                parse,
                affix_cost,
            },
        );
    }
    // One choice per stem: its classes ranked best first (fewest morphemes, then the class most entries have, then the cheapest affixes by the held counts, then the class id), the parse of the best. The whole word as the stem is just a stem whose classes are those that parse it whole (#1256). `best` already holds one entry per (stem, class), so two patterns offering the same pair were merged.
    let mut pairs: Vec<Ranked> = best.into_values().collect();
    pairs.sort_by(|a, b| {
        a.parse
            .morphemes
            .len()
            .cmp(&b.parse.morphemes.len())
            .then(
                b.class
                    .signature
                    .entry_count
                    .cmp(&a.class.signature.entry_count),
            )
            .then(a.affix_cost.cmp(&b.affix_cost))
            .then(a.class.signature.id.cmp(&b.class.signature.id))
            .then(a.stem.cmp(&b.stem))
    });
    let mut choices: Vec<StemChoice> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for pair in pairs {
        match at.get(&pair.stem) {
            Some(&index) => choices[index].classes.push(pair.class),
            None => {
                at.insert(pair.stem.clone(), choices.len());
                choices.push(StemChoice {
                    stem: pair.stem,
                    classes: vec![pair.class],
                    parse: pair.parse,
                });
            }
        }
    }
    let unoffered = limit.is_some_and(|limit| choices.len() > limit);
    if let Some(limit) = limit {
        choices.truncate(limit);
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
    Ok(answer(run, status, None, choices, more, not_tried))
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
    session: &Session,
    lexicon: &SuppliedLexiconRuntime,
    run: &mut Run<'_>,
    word: &str,
    form: CaseForm,
    stem: &str,
    class: &str,
) -> Result<StemsAnswer, ErrorBody> {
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
                classes: vec![StemClass::new(
                    session.grammar(),
                    resolved.signature.clone(),
                )],
                parse,
            })
            .collect(),
        complete: run.stop.is_none(),
        stop_reason: run.stop,
        limits: run.limits.clone(),
        classes_not_tried: None,
    };
    if stem.is_empty() || pg_lexicon::validate_shape(session.grammar(), &stem).is_err() {
        // A stem the orthography cannot write is a stem that does not parse the word, not a broken request.
        run.note(limit_code(pg_analyzer::LimitReason::InvalidShape));
        return Ok(answer(run, None));
    }
    if run.stop_now() {
        return Ok(answer(run, None));
    }
    let candidate = PreviewCandidate {
        stem: &stem,
        signatures: std::slice::from_ref(&id),
    };
    let morpher = lexicon
        .preview_morpher(&[candidate])
        .map_err(preview_error)?;
    let Some(outcome) = run.parse(&morpher, word, &ParseOptions::default()) else {
        return Ok(answer(run, None));
    };
    let parse = outcome
        .structured
        .iter()
        .filter(|analysis| {
            preview_choice(analysis).is_some_and(|(s, used)| s == stem && used == id)
        })
        .map(|analysis| stem_parse(session, &stem, analysis))
        .min_by_key(|parse| parse.morphemes.len());
    Ok(answer(run, parse))
}

/// Answers one `stems` request.
pub(crate) fn run(
    session: &Session,
    request: &StemsRequest,
    bounds: &Bounds,
) -> Result<StemsBody, ErrorBody> {
    // One snapshot of the counts serves every word of the request.
    let training = session.training();
    let started = Instant::now();
    let timeout = Duration::from_millis(request.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS));
    let new_run = || Run {
        bounds,
        started,
        timeout,
        stop: None,
        limits: Vec::new(),
        training: training.as_deref(),
    };
    // A grammar that cannot hold a lexicon is refused before any parse is spent on it.
    let lexicon = session.lexicon().map_err(lexicon_error)?;
    let morpher = session.parse_view().1;
    if let (Some(word), Some(stem), Some(class)) = (&request.word, &request.stem, &request.class) {
        let mut run = new_run();
        let nfd: String = word.nfd().collect();
        let (word, form) = searched_form(&mut run, &morpher, &nfd);
        let answer = preview(session, lexicon, &mut run, &word, form, stem, class)?;
        let class_info = class_info_of(lexicon, std::slice::from_ref(&answer));
        return Ok(StemsBody::Preview(StemsPreview { answer, class_info }));
    }
    let words = request.words.as_deref().unwrap_or_default();
    let limit = request.limit;
    // One wildcard parser per lexicon revision serves every word of every request: the runtime builds it once and holds it (a compiled artifact, not a memo). `limit` is a per-parse option, not part of the parser.
    let wildcards = lexicon
        .wildcard_morpher(MAX_WILDCARD_SYNTH)
        .map_err(lexicon_error)?;
    let mut results = Vec::with_capacity(words.len());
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
        let answer = propose(session, lexicon, &mut run, &word, form, limit, &wildcards)?;
        // A word cut short by the request's own deadline or a cancel is not finished: the client resumes at it.
        if matches!(run.stop, Some(StopReason::Deadline | StopReason::Cancelled)) {
            match run.request_ended() {
                Some(StopReason::Deadline) if first => {
                    results.push(answer);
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
    }
    let class_info = class_info_of(lexicon, &results);
    Ok(StemsBody::Proposals(StemsBatch {
        results,
        complete: stop.is_none(),
        stop_reason: stop,
        class_info,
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

#[cfg(test)]
mod tests {
    #[test]
    fn describe_lists_the_request_fields_the_schema_has() {
        super::super::tests_support::assert_request_fields::<super::StemsRequest>(
            &super::REQUEST_FIELDS,
        );
    }
}
