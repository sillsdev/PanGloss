//! `generate`: authored-identity generation with a per-seed rule trace.
//! Protocol: `docs/formats/serve-protocol.md`.

pub mod request;

use std::collections::HashSet;
use std::time::Duration;

use pg_grammar::model::Grammar;
use pg_lexicon::{GenerationCompletion, HostGenerationRequest, Revision, StructuredError};
use pg_parse::morpher::{
    GenerateStep, GeneratedSeed, Morpher, SeedItem, SeedSurface, SpanAnalysis,
    TracedGenerateLimits, TracedGenerateOutcome,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, ErrorCode, OpRequest};
use crate::ops::ServiceOp;
use crate::readings::{render_rule, render_surface_spans};
use crate::session::Session;
use crate::stop::StopReason;
use request::GenerateRequestError;

/// The generation work units one request may spend, and the default when it names none.
pub const DEFAULT_GENERATION_WORK_CAP: usize = pg_parse::engine_config::GENERATION_WORK_CAP;

/// Version of the `generate` op's request and response shapes.
const OP_VERSION: u32 = 1;
/// Version of the `generate --request` document the op nests under `request`.
const REQUEST_SCHEMA_VERSION: u32 = 1;

pub const DEFAULT_MAX_SEEDS: usize = 10_000;
pub const MAX_MAX_SEEDS: usize = 1_000_000;
pub const DEFAULT_MAX_TRACE_STEPS: usize = 50_000;
pub const MAX_MAX_TRACE_STEPS: usize = 5_000_000;
/// Most words an attested list may hold, inline or in a file.
pub const MAX_ATTESTED_WORDS: usize = 1_000_000;

/// A set of attested words, each in NFD so a composed and a decomposed spelling of one word agree.
pub type AttestedSet = HashSet<String>;

/// Reads a word list, one word per line, blank lines skipped, into an [`AttestedSet`].
pub fn load_attested_file(path: &str) -> Result<AttestedSet, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("cannot read word list {path}: {e}"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut set = AttestedSet::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if set.len() >= MAX_ATTESTED_WORDS && !set.contains(&line.nfd().collect::<String>()) {
            return Err(format!(
                "word list {path} has more than {MAX_ATTESTED_WORDS} words"
            ));
        }
        set.insert(line.nfd().collect());
    }
    Ok(set)
}

/// Every `stopReason` the op can emit, in the order `--describe` lists them.
pub const STOP_REASONS: [StopReason; 7] = [
    StopReason::SeedProductExceedsBudget,
    StopReason::WorkLimit,
    StopReason::Deadline,
    StopReason::TraceLimit,
    StopReason::SeedLimit,
    StopReason::MemoryLimit,
    StopReason::Cancelled,
];

/// Every `reason` a morpheme's null spans or an unattributed run can carry, in the order `--describe` lists them.
pub const SPAN_REASONS: [&str; 11] = [
    "span_unknown_truncation",
    "span_ambiguous_copy",
    "span_lost_by_rule",
    "nested_morph",
    "compound_unsupported",
    "repeated_morpheme",
    "morph_not_recorded",
    "segments_not_aligned",
    "inserted_by_rule",
    "no_morph_owner",
    "unrequested_morpheme",
];

/// Every error code the op can emit for a request that never ran.
pub const ERROR_CODES: [&str; 14] = [
    "bad_request",
    "request_too_large",
    "authored_identity_unavailable",
    "unknown_entry",
    "unknown_msa",
    "msa_not_owned_by_entry",
    "ambiguous_identity",
    "unsupported_msa_class",
    "unsupported_form_selection",
    "unknown_form",
    "unsupported_schema_version",
    "revision_conflict",
    "lexicon_unavailable",
    "internal",
];

/// Every cause `code` a `none` row of `generate --requests` can carry, in the order `--describe` lists them.
pub const NONE_CAUSES: [&str; 3] = ["no_stem_msa", "generated_empty", "cap"];
/// Error codes only a `target` row of `generate --requests` adds to the serve set.
pub const TARGET_ERROR_CODES: [&str; 2] = ["unknown_sense", "sense_not_owned_by_entry"];

impl ServiceOp for GenerateRequest {
    const NAME: &'static str = "generate";
    const PANIC_MESSAGE: &'static str = "generator panicked; see stderr";
    const WORK_CEILING: Option<u64> = Some(DEFAULT_GENERATION_WORK_CAP as u64);
    const REQUEST_FIELDS: &'static [&'static str] = &[
        "request",
        "trace",
        "maxSeeds",
        "maxTraceSteps",
        "maxWork",
        "wordTimeoutMs",
        "attestedWords",
        "attestedWordsFile",
        "maxMemMib",
        "analysis",
        "language",
        "grammarId",
    ];
    const ERROR_CODES: &'static [&'static str] = &ERROR_CODES;

    fn describe() -> Option<Value> {
        Some(describe())
    }

    fn dispatch(
        self,
        session: &Session,
        bounds: &Bounds,
    ) -> Result<(usize, AnswerBody), ErrorBody> {
        let slot = session.resolve_grammar(self.language.as_deref(), self.grammar_id.as_deref())?;
        let reply = match &self.analysis {
            Some(analysis) => {
                GenerateReply::Analysis(from_analysis(session, slot, analysis, bounds)?)
            }
            None => GenerateReply::Request(Box::new(run_slot(session, slot, &self, bounds)?)),
        };
        Ok((slot, AnswerBody::Generate(reply)))
    }
}

/// The `interfaces.serveOps.generate` capability document.
pub fn describe() -> Value {
    json!({
        "version": OP_VERSION,
        "trace": true,
        "requestSchema": REQUEST_SCHEMA_VERSION,
        "requestFields": {
            "request": "the generate --request v1 object; a root or stem morpheme may carry formGuid to run only the seeds that use that form (an affix may not); morphemes[] items may carry ruleId matching constrain nextMorphemes[].ruleId to disambiguate multi-rule MSAs (cross-checked against entryGuid/msaGuid/msaClass when also sent; unknown ruleId is bad_request reason unknown_rule, disagreement is bad_request reason rule_identity_mismatch); morphemes[] expects outer-to-inner order (reversed constrain firing order)",
            "attestedWords": "array of strings; each surface then carries attested, true when its NFD form is in the list",
            "attestedWordsFile": "path to a word list, one word per line; as attestedWords. At most one of the two",
            "trace": "boolean, default false; true records each surface's rule steps",
            "maxSeeds": "integer >= 1",
            "maxTraceSteps": "integer >= 1; counts retained trace nodes across every seed",
            "maxWork": "integer >= 1; lowers the generation cap for this request",
            "wordTimeoutMs": "integer >= 0; wall-clock deadline for this request",
            "analysis": "{revision, analysis}: one structured analysis of parse verdict and that verdict's revision; the answer is revision, analysis, words, complete, stopReason and completion. Exclusive with request and with every other field but language, grammarId and wordTimeoutMs; a cancel or the deadline stops it between affix orders and the answer is then complete false with its stopReason. A lexicon that has moved on is revision_conflict",
            "maxMemMib": "integer >= 1; most retained memory for this request, at most the server's --word-mem-cap-mib",
            "language": "target grammar by language tag (ASCII case-insensitive); exclusive with grammarId; required when the session holds more than one grammar",
            "grammarId": "target grammar by ready.grammars[].grammarId (exact); exclusive with language; required when the session holds more than one grammar",
        },
        "limits": {
            "generationCap": DEFAULT_GENERATION_WORK_CAP,
            "maxSeeds": {"default": DEFAULT_MAX_SEEDS, "max": MAX_MAX_SEEDS},
            "maxTraceSteps": {"default": DEFAULT_MAX_TRACE_STEPS, "max": MAX_MAX_TRACE_STEPS},
        },
        "stopReasons": STOP_REASONS,
        "errorCodes": ERROR_CODES,
        "analysisResultFields": ["revision", "analysis", "words", "complete", "stopReason", "completion"],
        "resultFields": ["complete", "stopReason", "workUnits", "seedChoices", "traceSteps", "limits", "seeds"],
        "seedFields": ["seedKey", "allomorphs", "surfaces", "traceTruncated"],
        "surfaceFields": ["surface", "derivations", "attested", "steps", "stepsUnresolved", "alternatives", "normalized", "morphSpans"],
        "morphSpanFields": ["derivations", "segmentCount", "morphemes", "unattributed"],
        "morphemeSpanFields": ["item", "spans", "reason", "rule"],
        "spanFields": ["segments", "offsets"],
        "unattributedFields": ["segments", "offsets", "reason", "rule"],
        "spanReasons": SPAN_REASONS,
        "allomorphFields": ["role", "entryGuid", "msaGuid", "allomorphId", "formGuid", "shape", "ruleName"],
        "suppliedRoot": "request.root may be {entryGuid: a pgl_ id the active lexicon holds as an active root, msaClass?: MoStemMsa | null}; msaGuid and formGuid (including null) are refused with reason supplied_root_field; a malformed pgl_ id is bad_request with reason invalid_supplied_id; an active lexicon missing the id is bad_request with reason unknown_supplied_root; no lexicon or a pgl_ id in morphemes[] is bad_request with reason supplied_root_unavailable. Official UUIDs target the unoverridden grammar entry. One seed set per class signature (seedKey s<n>/r0/p<selection> when there are several)",
        "ruleFields": ["kind", "id", "name", "guid"],
        "stepFields": ["stratum", "rule", "input", "output", "subrule"],
        "batch": {
            "note": "generate --requests only; serve refuses these fields. One input row gives one output row per root MSA and combination",
            "requestFields": {
                "target": "{entryGuid (required), senseGuid?, msaGuid?}; without an msaGuid every stem MSA of the entry is generated, each row naming the msaGuid used; exclusive with request",
                "cell": "{msas: [ref, ...] | [[ref, ...], ...]}; ref is {entryGuid, msaGuid, msaClass} of an inflectional, derivational or unclassified affix MSA (or stem); an array of refs is one combination, an array of arrays one each",
                "maxWorkPerCombo": "integer >= 1; most work one combination may use; maxWork is the total for the whole row, shared by every combination",
            },
            "rowFields": ["status", "cause", "target", "cellIndex", "comboKey", "trace"],
            "statuses": ["ok", "none", "error"],
            "noneCauses": NONE_CAUSES,
            "extraErrorCodes": TARGET_ERROR_CODES,
        },
    })
}

/// A `generate` request: the `generate --request` v1 document, plus how far to go and what to mark.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GenerateRequest {
    /// The `generate --request` v1 object (`docs/generation.md`); a root or stem morpheme may carry `formGuid` to run
    /// only the seeds that use that form (an affix may not). Required by the op; the cold batch's `target` rows omit it.
    #[serde(default)]
    pub request: Option<Value>,
    /// Record each surface's rule steps. Default false.
    #[serde(default)]
    pub trace: bool,
    /// Most allomorph choices tried, 1 to 1000000; default 10000.
    #[serde(default)]
    pub max_seeds: Option<u64>,
    /// Most trace nodes kept across every seed, 1 to 5000000; default 50000.
    #[serde(default)]
    pub max_trace_steps: Option<u64>,
    /// Each surface then carries `attested`, true when its NFD form is in the list. At most one of the two lists.
    #[serde(default)]
    pub attested_words: Option<Vec<String>>,
    /// A word list file, one word per line; as `attestedWords`.
    #[serde(default)]
    pub attested_words_file: Option<String>,
    /// `{revision, analysis}`: generate the words of one structured analysis that `parse` with `verdict` gave, with
    /// that verdict's revision. Exclusive with `request` and with every other field but `language`, `grammarId` and `wordTimeoutMs`.
    #[serde(default)]
    #[cfg_attr(feature = "schema", schemars(schema_with = "analysis_request_schema"))]
    pub analysis: Option<Value>,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

fn bad(message: impl Into<String>) -> ErrorBody {
    ErrorBody::new(ErrorCode::BadRequest, message)
}

/// A count request field's value: absent is `default`, else `min` to `max`.
fn bounded_count(
    key: &str,
    given: Option<u64>,
    default: usize,
    max: usize,
    min: usize,
) -> Result<usize, ErrorBody> {
    match given {
        None => Ok(default),
        Some(n) if (n as usize) < min || n > max as u64 => {
            Err(bad(format!("\"{key}\" must be between {min} and {max}")))
        }
        Some(n) => Ok(n as usize),
    }
}

impl OpRequest for GenerateRequest {
    fn validate(&self) -> Result<(), String> {
        if self.analysis.is_some() {
            let unused = [
                ("request", self.request.is_some()),
                ("trace", self.trace),
                ("maxSeeds", self.max_seeds.is_some()),
                ("maxTraceSteps", self.max_trace_steps.is_some()),
                ("attestedWords", self.attested_words.is_some()),
                ("attestedWordsFile", self.attested_words_file.is_some()),
            ];
            if let Some((name, _)) = unused.iter().find(|(_, sent)| *sent) {
                return Err(format!("\"analysis\" cannot be combined with \"{name}\""));
            }
            return Ok(());
        }
        if self.attested_words.is_some() && self.attested_words_file.is_some() {
            return Err("send at most one of \"attestedWords\" and \"attestedWordsFile\"".into());
        }
        if self
            .attested_words
            .as_ref()
            .is_some_and(|words| words.len() > MAX_ATTESTED_WORDS)
        {
            return Err(format!(
                "\"attestedWords\" holds at most {MAX_ATTESTED_WORDS} words"
            ));
        }
        self.bounds().map(|_| ()).map_err(|e| e.message)
    }
}

impl GenerateRequest {
    /// The two count fields, each inside its bounds: `(maxSeeds, maxTraceSteps)`.
    fn bounds(&self) -> Result<(usize, usize), ErrorBody> {
        Ok((
            bounded_count(
                "maxSeeds",
                self.max_seeds,
                DEFAULT_MAX_SEEDS,
                MAX_MAX_SEEDS,
                1,
            )?,
            bounded_count(
                "maxTraceSteps",
                self.max_trace_steps,
                DEFAULT_MAX_TRACE_STEPS,
                MAX_MAX_TRACE_STEPS,
                1,
            )?,
        ))
    }

    /// The limits, trace and attested fields as the op uses them, with the work, time, memory and cancel `bounds`
    /// the envelope resolved; `default_attested` marks surfaces when the request names no list of its own. Reads the
    /// word list file when one is named.
    pub fn options(
        &self,
        default_attested: Option<&AttestedSet>,
        bounds: &Bounds,
    ) -> Result<Options, ErrorBody> {
        let (max_seeds, max_trace_steps) = self.bounds()?;
        let attested = match (&self.attested_words, &self.attested_words_file) {
            (Some(words), None) => Some(words.iter().map(|w| w.nfd().collect()).collect()),
            (None, Some(path)) => Some(load_attested_file(path).map_err(bad)?),
            _ => default_attested.cloned(),
        };
        Ok(Options {
            trace: self.trace,
            max_seeds,
            max_trace_steps,
            max_work: bounds
                .requested_work()
                .unwrap_or(DEFAULT_GENERATION_WORK_CAP),
            max_work_per_combo: None,
            timeout: bounds.requested_time(),
            word_mem_cap: bounds.mem_bytes(),
            cancel: Some(bounds.cancel_flag()),
            attested,
        })
    }
}

/// What a generation runs under, once the request's fields are read.
#[derive(Clone)]
pub struct Options {
    pub trace: bool,
    pub max_seeds: usize,
    pub max_trace_steps: usize,
    pub max_work: usize,
    /// Batch `target` rows only: the most work one combination may use, inside the row's total `max_work`.
    pub max_work_per_combo: Option<usize>,
    pub timeout: Option<Duration>,
    /// Retained per-word parser state, in bytes.
    pub word_mem_cap: Option<usize>,
    /// Set from elsewhere to stop the run.
    pub cancel: Option<pg_fst::work::CancelFlag>,
    /// The list each surface is marked against; `None` adds no `attested` field.
    pub attested: Option<AttestedSet>,
}

/// The bounds of a `generate --requests` row, which has no session: the request's `limits` under the op's own ceiling.
pub fn batch_bounds(limits: Option<&crate::envelope::Limits>) -> Result<Bounds, ErrorBody> {
    let ceiling = Some(DEFAULT_GENERATION_WORK_CAP as u64);
    let cancel = crate::bounds::CancelToken::new();
    Bounds::new(
        limits,
        &crate::envelope::Limits::default(),
        ceiling,
        &cancel,
    )
}

/// The `stopReason` of an op error for a failed nested `request` document.
pub fn request_error(error: GenerateRequestError) -> ErrorBody {
    let message = error.to_string();
    let (code, reason) = match error {
        GenerateRequestError::RequestTooLarge { .. } => (ErrorCode::RequestTooLarge, None),
        GenerateRequestError::UnsupportedSchemaVersion { .. } => {
            (ErrorCode::UnsupportedSchemaVersion, None)
        }
        GenerateRequestError::UnsupportedMsaClass { .. } => (ErrorCode::UnsupportedMsaClass, None),
        GenerateRequestError::UnsupportedFormSelection { .. } => {
            (ErrorCode::UnsupportedFormSelection, None)
        }
        GenerateRequestError::UnknownForm { .. } => (ErrorCode::UnknownForm, None),
        GenerateRequestError::AuthoredIdentityUnavailable => {
            (ErrorCode::AuthoredIdentityUnavailable, None)
        }
        GenerateRequestError::UnknownEntry { .. } => (ErrorCode::UnknownEntry, None),
        GenerateRequestError::UnknownMsa { .. } => (ErrorCode::UnknownMsa, None),
        GenerateRequestError::MsaNotOwnedByEntry { .. } => (ErrorCode::MsaNotOwnedByEntry, None),
        GenerateRequestError::AmbiguousIdentity { .. } => (ErrorCode::AmbiguousIdentity, None),
        GenerateRequestError::SuppliedRootUnavailable { .. } => {
            (ErrorCode::BadRequest, Some("supplied_root_unavailable"))
        }
        GenerateRequestError::SuppliedRootField { .. } => {
            (ErrorCode::BadRequest, Some("supplied_root_field"))
        }
        GenerateRequestError::InvalidSuppliedId { .. } => {
            (ErrorCode::BadRequest, Some("invalid_supplied_id"))
        }
        GenerateRequestError::UnknownRule { .. } => (ErrorCode::BadRequest, Some("unknown_rule")),
        GenerateRequestError::RuleIdentityMismatch { .. } => {
            (ErrorCode::BadRequest, Some("rule_identity_mismatch"))
        }
        _ => (ErrorCode::BadRequest, None),
    };
    let body = ErrorBody::new(code, message);
    match reason {
        Some(reason) => body.with_field("reason", reason),
        None => body,
    }
}

/// The answer to `generate`: the seeds of a `request`, or the words of an `analysis`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum GenerateReply {
    Request(Box<GenerateAnswer>),
    Analysis(AnalysisWords),
}

/// The answer to `generate` with `analysis`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AnalysisWords {
    pub revision: Revision,
    /// The analysis the words were generated from, with each supplied root as the lexicon holds it.
    #[cfg_attr(feature = "schema", schemars(schema_with = "opaque_object_schema"))]
    pub analysis: Value,
    pub words: Vec<String>,
    /// `false` when a cancel, the deadline or a generation limit stopped the synthesis: `words` then holds only those found first.
    pub complete: bool,
    #[serde(rename = "stopReason")]
    pub stop_reason: Option<StopReason>,
    /// `notAssessed`: `complete` does not say there is no other word of this analysis.
    #[cfg_attr(feature = "schema", schemars(schema_with = "completion_schema"))]
    pub completion: GenerationCompletion,
}

#[cfg(feature = "schema")]
fn opaque_object_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type": "object"})
}

#[cfg(feature = "schema")]
fn completion_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type": "string", "enum": ["notAssessed"]})
}

#[cfg(feature = "schema")]
fn analysis_request_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": ["object", "null"],
        "properties": {"revision": {"type": "string"}, "analysis": {"type": "object"}},
        "required": ["revision", "analysis"],
        "additionalProperties": false
    })
}

/// A lexicon refusal of a generation from an analysis, as the service answers it.
fn generation_error(error: StructuredError, current: &Revision) -> ErrorBody {
    match error.code.as_str() {
        "revision_conflict" => ErrorBody::new(ErrorCode::RevisionConflict, error.message)
            .with_field("revision", json!(current)),
        code => bad(error.message.clone()).with_field("reason", code),
    }
}

/// The words of one structured analysis, by [`pg_lexicon::SuppliedLexiconRuntime::generate_host_analysis`].
fn from_analysis(
    session: &Session,
    slot_idx: usize,
    analysis: &Value,
    bounds: &Bounds,
) -> Result<AnalysisWords, ErrorBody> {
    if bounds.requested_work().is_some() || bounds.mem_bytes().is_some() {
        return Err(bad("\"analysis\" takes no \"maxWork\" or \"maxMemMib\""));
    }
    let request: HostGenerationRequest =
        serde_path_to_error::deserialize(analysis).map_err(|e| {
            bad(format!(
                "\"analysis\": {}",
                crate::envelope::field_message(&e)
            ))
        })?;
    let lexicon = session
        .lexicon_of(slot_idx)
        .map_err(|e| ErrorBody::new(ErrorCode::LexiconUnavailable, e.message))?;
    let run = pg_parse::bounded::RunBounds {
        timeout: bounds.requested_time(),
        cancel: Some(bounds.cancel_flag()),
        ..Default::default()
    };
    let (result, stop) = lexicon
        .generate_host_analysis_bounded(request, &run)
        .map_err(|e| generation_error(e, lexicon.snapshot().revision()))?;
    let analysis = serde_json::to_value(result.analysis)
        .map_err(|e| ErrorBody::new(ErrorCode::RenderFailed, e.to_string()))?;
    Ok(AnalysisWords {
        revision: result.revision,
        analysis,
        words: result.words,
        completion: result.completion,
        complete: stop.is_none(),
        stop_reason: stop.map(StopReason::from),
    })
}

/// The answer to a `generate` `request`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct GenerateAnswer {
    /// True when every seed was examined.
    pub complete: bool,
    /// One of `stopReasons` in the capability document, when `complete` is false.
    pub stop_reason: Option<StopReason>,
    pub work_units: usize,
    pub seed_choices: usize,
    pub trace_steps: usize,
    pub limits: GenerateLimits,
    pub seeds: Vec<Seed>,
}

/// The limits one generation ran under.
#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct GenerateLimits {
    pub generation_cap: usize,
    pub max_seeds: usize,
    pub max_trace_steps: usize,
}

/// One choice of allomorphs and the surfaces it generated.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Seed {
    pub seed_key: String,
    pub allomorphs: Vec<SeedAllomorph>,
    /// The trace cap cut this seed's trace short, so its steps may be missing.
    pub trace_truncated: bool,
    pub surfaces: Vec<Surface>,
}

/// One morpheme of a seed.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SeedAllomorph {
    /// `root`, `nonHead` or `rule`.
    pub role: &'static str,
    pub entry_guid: Option<String>,
    pub msa_guid: Option<String>,
    pub allomorph_id: Option<u32>,
    pub form_guid: Option<String>,
    pub shape: Option<String>,
    pub rule_name: Option<String>,
}

/// One generated surface.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Surface {
    pub surface: String,
    /// How many words of this seed reached the surface.
    pub derivations: usize,
    /// Present when an attested list was given: the surface's NFD form is in it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attested: Option<bool>,
    /// Present only when `trace` was asked for.
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub trace: Option<SurfaceTrace>,
}

/// What a surface adds under `trace`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SurfaceTrace {
    /// The one derivation in application order; empty when none could be proven or several reached the surface.
    pub steps: Vec<Step>,
    pub steps_unresolved: bool,
    /// Each distinct derivation, when more than one reached the surface.
    pub alternatives: Vec<Vec<Step>>,
    /// The surface in NFD, when it is not NFD already; offsets in `morphSpans` index this form.
    pub normalized: Option<String>,
    /// One entry per distinct answer the surface's derivations gave: which segments each morpheme occupies.
    pub morph_spans: Vec<Value>,
}

/// One rule application of a derivation.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Step {
    pub stratum: String,
    /// `{kind, id, name, guid}`.
    pub rule: Value,
    pub input: String,
    pub output: String,
    pub subrule: Option<i32>,
}

/// Runs one `generate` op. `Err` means the request never ran; a cap or deadline is an `Ok` answer with `complete: false`.
pub(crate) fn run_slot(
    session: &Session,
    slot_idx: usize,
    request: &GenerateRequest,
    bounds: &Bounds,
) -> Result<GenerateAnswer, ErrorBody> {
    let morpher = session.grammar_morpher_of(slot_idx);
    // Supplied-root synthesis never reads the parse overlay, so reusing the grammar morpher avoids overlay build/lock and revision skew.
    answer_with_lexicon(
        session.grammar_of(slot_idx),
        morpher,
        &|| {
            let snapshot = session.lexicon_of(slot_idx).ok()?.snapshot();
            Some((std::sync::Arc::clone(morpher), snapshot))
        },
        request,
        None,
        bounds,
    )
}

/// `analysis` is a session's: it is read against the lexicon, which a `generate --requests` run does not have.
pub fn refuse_analysis(request: &GenerateRequest) -> Result<(), ErrorBody> {
    match request.analysis {
        Some(_) => Err(bad("generate --requests does not take \"analysis\"")),
        None => Ok(()),
    }
}

/// The parser that sees the supplied roots and the lexicon snapshot that holds them.
pub type SuppliedView = Option<(
    std::sync::Arc<Morpher>,
    std::sync::Arc<pg_lexicon::LexiconSnapshot>,
)>;

/// The `generate` answer on a grammar and parser without a session, with the attested list a request without its own falls back to.
/// The cold `generate --requests` rows without `--lexicon` are this answer.
pub fn answer(
    grammar: &Grammar,
    morpher: &Morpher,
    request: &GenerateRequest,
    default_attested: Option<&AttestedSet>,
    bounds: &Bounds,
) -> Result<GenerateAnswer, ErrorBody> {
    answer_with_lexicon(
        grammar,
        morpher,
        &|| None,
        request,
        default_attested,
        bounds,
    )
}

/// [`answer`] where `supplied` gives the parser and lexicon snapshot holding active user-supplied roots: a `root.entryGuid` that is a `pgl_` id generates from that entry's active roots on that parser, and one the lexicon does not hold is `bad_request` with `reason: "unknown_supplied_root"` naming the id.
pub fn answer_with_lexicon(
    grammar: &Grammar,
    morpher: &Morpher,
    supplied: &dyn Fn() -> SuppliedView,
    request: &GenerateRequest,
    default_attested: Option<&AttestedSet>,
    bounds: &Bounds,
) -> Result<GenerateAnswer, ErrorBody> {
    refuse_analysis(request)?;
    let options = request.options(default_attested, bounds)?;
    let document = request
        .request
        .as_ref()
        .ok_or_else(|| bad("\"request\" is required"))?;
    let bytes = serde_json::to_vec(document).map_err(|e| bad(e.to_string()))?;
    let validated = request::parse_request_json(&bytes).map_err(request_error)?;
    if request::is_supplied_entry_id(&validated.root.entry_guid) {
        let Some((supplied_morpher, lexicon)) = supplied() else {
            return Err(bad(format!(
                "root.entryGuid {} is a supplied root, and no lexicon is available here (send the `lexicon` op or pass --lexicon to generate --requests)",
                validated.root.entry_guid
            ))
            .with_field("reason", "supplied_root_unavailable"));
        };
        return answer_supplied(grammar, &supplied_morpher, &lexicon, &validated, &options);
    }
    let request::ResolvedRequest {
        root,
        others,
        filter,
    } = request::resolve_request(grammar, &validated).map_err(request_error)?;
    let limits = TracedGenerateLimits {
        work_limit: options.max_work,
        timeout: options.timeout.or(morpher.word_timeout()),
        max_seeds: options.max_seeds,
        max_trace_nodes: options.trace.then_some(options.max_trace_steps),
    };
    let outcome = morpher.generate_words_traced_bounded(
        root,
        &others,
        pg_featstruct::FeatureStruct::EMPTY,
        &limits,
        &filter,
        &pg_parse::bounded::RunBounds {
            word_mem_cap: options.word_mem_cap,
            cancel: options.cancel.clone(),
            ..Default::default()
        },
    );
    Ok(render(&options, &outcome))
}

/// The `generate` answer for a supplied root: one run per active realization of the entry (one per class signature), their seeds in one answer. Limits are shared so the combined answer never exceeds one run's bounds.
fn answer_supplied(
    grammar: &Grammar,
    morpher: &Morpher,
    lexicon: &pg_lexicon::LexiconSnapshot,
    validated: &request::ValidatedGenerateRequest,
    options: &Options,
) -> Result<GenerateAnswer, ErrorBody> {
    let id = &validated.root.entry_guid;
    let roots = lexicon.roots_of(id);
    if roots.is_empty() {
        return Err(bad(format!(
            "root.entryGuid {id} is not an active supplied root in this lexicon; load the LexiconDocument that adds it first (an entry that is inactive, superseded, or was removed is not one)"
        ))
        .with_field("reason", "unknown_supplied_root"));
    }
    let others = request::resolve_others(grammar, validated).map_err(request_error)?;
    let mut merged = TracedGenerateOutcome {
        seeds: Vec::new(),
        stop_reason: None,
        work_units: 0,
        seed_choices: 0,
        trace_nodes: 0,
    };
    let many = roots.len() > 1;
    for (index, root) in roots.into_iter().enumerate() {
        let limits = TracedGenerateLimits {
            work_limit: options.max_work.saturating_sub(merged.work_units),
            timeout: options.timeout.or(morpher.word_timeout()),
            max_seeds: options.max_seeds.saturating_sub(merged.seed_choices),
            max_trace_nodes: options
                .trace
                .then_some(options.max_trace_steps.saturating_sub(merged.trace_nodes)),
        };
        let mut outcome = morpher.generate_words_traced_supplied(
            root,
            &others.others,
            pg_featstruct::FeatureStruct::EMPTY,
            &limits,
            &others.filter,
            &pg_parse::bounded::RunBounds {
                word_mem_cap: options.word_mem_cap,
                cancel: options.cancel.clone(),
                ..Default::default()
            },
        );
        if many {
            for seed in &mut outcome.seeds {
                seed.seed_key = format!("s{index}/{}", seed.seed_key);
            }
        }
        merged.seeds.append(&mut outcome.seeds);
        merged.work_units = merged.work_units.saturating_add(outcome.work_units);
        merged.seed_choices = merged.seed_choices.saturating_add(outcome.seed_choices);
        merged.trace_nodes = merged.trace_nodes.saturating_add(outcome.trace_nodes);
        if outcome.stop_reason.is_some() {
            merged.stop_reason = outcome.stop_reason;
            break;
        }
    }
    Ok(render(options, &merged))
}

/// An outcome as the answer's members.
pub fn render(options: &Options, outcome: &TracedGenerateOutcome) -> GenerateAnswer {
    GenerateAnswer {
        complete: outcome.stop_reason.is_none(),
        stop_reason: outcome.stop_reason.map(StopReason::from),
        work_units: outcome.work_units,
        seed_choices: outcome.seed_choices,
        trace_steps: outcome.trace_nodes,
        limits: GenerateLimits {
            generation_cap: options.max_work,
            max_seeds: options.max_seeds,
            max_trace_steps: options.max_trace_steps,
        },
        seeds: outcome
            .seeds
            .iter()
            .map(|seed| render_seed(options, seed))
            .collect(),
    }
}

fn render_seed(options: &Options, seed: &GeneratedSeed) -> Seed {
    Seed {
        seed_key: seed.seed_key.clone(),
        allomorphs: seed.items.iter().map(render_item).collect(),
        trace_truncated: seed.trace_truncated,
        surfaces: seed
            .surfaces
            .iter()
            .map(|s| render_surface(options, s))
            .collect(),
    }
}

/// One morpheme of a seed, as the answer lists it.
pub fn render_item(item: &SeedItem) -> SeedAllomorph {
    SeedAllomorph {
        role: item.role.code(),
        entry_guid: item.entry_guid.clone(),
        msa_guid: item.msa_guid.clone(),
        allomorph_id: item.allomorph_id,
        form_guid: item.form_guid.clone(),
        shape: item.shape.clone(),
        rule_name: item.rule_name.clone(),
    }
}

fn render_surface(options: &Options, surface: &SeedSurface) -> Surface {
    Surface {
        surface: surface.surface.clone(),
        derivations: surface.derivations,
        attested: options
            .attested
            .as_ref()
            .map(|attested| attested.contains(&surface.surface.nfd().collect::<String>())),
        trace: options.trace.then(|| SurfaceTrace {
            steps: render_steps(&surface.steps),
            steps_unresolved: surface.steps_unresolved,
            alternatives: surface
                .alternatives
                .iter()
                .map(|steps| render_steps(steps))
                .collect(),
            normalized: surface.normalized.clone(),
            morph_spans: surface.morph_spans.iter().map(render_analysis).collect(),
        }),
    }
}

fn render_analysis(analysis: &SpanAnalysis) -> Value {
    let mut value = render_surface_spans(&analysis.spans);
    value["derivations"] = json!(analysis.derivations);
    value
}

fn render_steps(steps: &[GenerateStep]) -> Vec<Step> {
    steps
        .iter()
        .map(|step| Step {
            stratum: step.stratum.clone(),
            rule: render_rule(&step.rule),
            input: step.input.clone(),
            output: step.output.clone(),
            subrule: step.subrule,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readings::render_span;
    use pg_parse::morpher::{
        ItemSpans, SegmentSpan, SpanReason, StepRule, SurfaceSpans, UnattributedSpan,
    };

    fn keys(value: &Value) -> Vec<String> {
        let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        keys
    }

    fn declared(field: &str) -> Vec<String> {
        let mut names: Vec<String> = describe()[field]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn attested_compares_composed_and_decomposed_spellings_as_one_word() {
        let request: GenerateRequest =
            serde_json::from_value(json!({"attestedWords": ["cafe\u{301}"]})).unwrap();
        let options = request
            .options(None, &Bounds::unbounded(&crate::bounds::CancelToken::new()))
            .unwrap();
        let surface = |text: &str| SeedSurface {
            surface: text.into(),
            steps: Vec::new(),
            derivations: 1,
            steps_unresolved: false,
            alternatives: Vec::new(),
            morph_spans: Vec::new(),
            normalized: None,
        };
        let attested = |text: &str| render_surface(&options, &surface(text)).attested;
        assert_eq!(attested("caf\u{e9}"), Some(true));
        assert_eq!(attested("cafe\u{301}"), Some(true));
        assert_eq!(attested("cafes"), Some(false));
    }

    #[test]
    fn a_word_list_file_ignores_a_leading_byte_order_mark() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("words.txt");
        std::fs::write(&path, "\u{feff}rannas\nother\n").unwrap();
        let set = load_attested_file(path.to_str().unwrap()).unwrap();
        assert!(set.contains("rannas") && set.contains("other"), "{set:?}");
    }

    #[test]
    fn unattributed_runs_and_null_morphemes_carry_exactly_the_declared_fields() {
        let rule = StepRule {
            kind: "phon",
            id: "p".into(),
            name: Some("Epenthesis".into()),
            guid: None,
        };
        let span = SegmentSpan {
            segments: (1, 2),
            offsets: Some((1, 2)),
        };
        let analysis = SpanAnalysis {
            derivations: 1,
            spans: SurfaceSpans {
                segment_count: 3,
                morphemes: vec![ItemSpans {
                    item: 0,
                    spans: None,
                    reason: Some(SpanReason {
                        code: "span_lost_by_rule",
                        rule: Some(rule.clone()),
                    }),
                }],
                unattributed: vec![UnattributedSpan {
                    span,
                    reason: SpanReason {
                        code: "inserted_by_rule",
                        rule: Some(rule),
                    },
                }],
            },
        };
        let value = render_analysis(&analysis);
        assert_eq!(keys(&value), declared("morphSpanFields"));
        assert_eq!(keys(&value["morphemes"][0]), declared("morphemeSpanFields"));
        assert_eq!(value["morphemes"][0]["spans"], Value::Null);
        assert_eq!(value["morphemes"][0]["rule"]["name"], "Epenthesis");
        assert_eq!(
            keys(&value["unattributed"][0]),
            declared("unattributedFields")
        );
        assert_eq!(
            keys(&render_span(&span)),
            declared("spanFields"),
            "a run's own fields"
        );
        for code in ["span_lost_by_rule", "inserted_by_rule"] {
            assert!(SPAN_REASONS.contains(&code));
        }
    }

    fn load_kat_fixture() -> std::sync::Arc<Grammar> {
        const FWDATA: &str =
            include_str!("../../../../../docs/divergences/evidence/071/kat-fixture-with-k.fwdata");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kat.fwdata");
        std::fs::write(&path, FWDATA).unwrap();
        pg_load::load(
            pg_load::Source::Path(&path),
            &pg_load::LoadOptions::default(),
        )
        .expect("kat fixture loads")
        .grammar
    }

    #[test]
    fn generate_omitted_msa_class_matches_explicit_and_errors_cleanly() {
        let grammar = load_kat_fixture();
        let root_entry = "00000000-0000-0000-0000-000000000040";
        let root_msa = "00000000-0000-0000-0000-000000000042";
        let affix_entry = "00000000-0000-0000-0000-000000000050";
        let affix_msa = "00000000-0000-0000-0000-000000000052";
        let missing_guid = "00000000-0000-0000-0000-000000009999";

        let explicit = crate::ops::test_support_ask::ask(
            &grammar,
            DEFAULT_GENERATION_WORK_CAP,
            "generate",
            &json!({
                "request": {
                    "schemaVersion": 1,
                    "root": {"entryGuid": root_entry, "msaGuid": root_msa, "msaClass": "MoStemMsa"},
                    "morphemes": [{"entryGuid": affix_entry, "msaGuid": affix_msa, "msaClass": "MoInflAffMsa"}],
                }
            }),
        );
        let omitted = crate::ops::test_support_ask::ask(
            &grammar,
            DEFAULT_GENERATION_WORK_CAP,
            "generate",
            &json!({
                "request": {
                    "schemaVersion": 1,
                    "root": {"entryGuid": root_entry, "msaGuid": root_msa},
                    "morphemes": [{"entryGuid": affix_entry, "msaGuid": affix_msa}],
                }
            }),
        );
        assert_eq!(explicit["type"], "result", "{explicit}");
        assert_eq!(omitted, explicit);

        let unknown_msa = crate::ops::test_support_ask::ask(
            &grammar,
            DEFAULT_GENERATION_WORK_CAP,
            "generate",
            &json!({
                "request": {
                    "schemaVersion": 1,
                    "root": {"entryGuid": root_entry, "msaGuid": missing_guid},
                    "morphemes": [],
                }
            }),
        );
        assert_eq!(unknown_msa["type"], "error", "{unknown_msa}");
        assert_eq!(unknown_msa["code"], "unknown_msa", "{unknown_msa}");

        let unknown_entry = crate::ops::test_support_ask::ask(
            &grammar,
            DEFAULT_GENERATION_WORK_CAP,
            "generate",
            &json!({
                "request": {
                    "schemaVersion": 1,
                    "root": {"entryGuid": missing_guid, "msaGuid": root_msa},
                    "morphemes": [],
                }
            }),
        );
        assert_eq!(unknown_entry["type"], "error", "{unknown_entry}");
        assert_eq!(unknown_entry["code"], "unknown_entry", "{unknown_entry}");

        let not_owned = crate::ops::test_support_ask::ask(
            &grammar,
            DEFAULT_GENERATION_WORK_CAP,
            "generate",
            &json!({
                "request": {
                    "schemaVersion": 1,
                    "root": {"entryGuid": root_entry, "msaGuid": affix_msa},
                    "morphemes": [],
                }
            }),
        );
        assert_eq!(not_owned["type"], "error", "{not_owned}");
        assert_eq!(not_owned["code"], "msa_not_owned_by_entry", "{not_owned}");

        let affix_as_root = crate::ops::test_support_ask::ask(
            &grammar,
            DEFAULT_GENERATION_WORK_CAP,
            "generate",
            &json!({
                "request": {
                    "schemaVersion": 1,
                    "root": {"entryGuid": affix_entry, "msaGuid": affix_msa},
                    "morphemes": [],
                }
            }),
        );
        assert_eq!(affix_as_root["type"], "error", "{affix_as_root}");
        assert_eq!(affix_as_root["code"], "bad_request", "{affix_as_root}");
        assert!(
            affix_as_root["message"]
                .as_str()
                .is_some_and(|m| m.contains("WrongRootMsaClass") && m.contains("MoInflAffMsa")),
            "{affix_as_root}"
        );
    }

    #[test]
    fn generate_rule_id_disambiguates_multi_rule_msa_and_cross_checks_identity() {
        let mut grammar = std::sync::Arc::try_unwrap(load_kat_fixture())
            .unwrap_or_else(|_| panic!("kat fixture should have a unique Arc"));
        let root_entry = "00000000-0000-0000-0000-000000000040";
        let root_msa = "00000000-0000-0000-0000-000000000042";
        let affix_entry = "00000000-0000-0000-0000-000000000050";
        let affix_msa = "00000000-0000-0000-0000-000000000052";
        let other_guid = "00000000-0000-0000-0000-000000000099";

        // Duplicate the affix rule so two compiled rules share the exact same (entryGuid, msaGuid).
        let orig_idx = grammar
            .mrules
            .iter()
            .position(|r| {
                r.morpheme().is_some_and(|m| {
                    grammar.morphemes[m.0 as usize]
                        .owner
                        .as_ref()
                        .is_some_and(|o| o.entry_guid == affix_entry)
                        && grammar.morphemes[m.0 as usize].source_msa_guid.as_deref()
                            == Some(affix_msa)
                })
            })
            .expect("affix rule in kat fixture");
        let mut grammar_copy = std::sync::Arc::try_unwrap(load_kat_fixture())
            .unwrap_or_else(|_| panic!("kat fixture should have a unique Arc"));
        let dup_def = grammar_copy.mrules.swap_remove(orig_idx);
        let dup_idx = grammar.mrules.len();
        grammar.mrules.push(dup_def);
        grammar.strata[0]
            .mrules
            .push(pg_grammar::model::MRuleId(dup_idx as u32));
        let identities = pg_grammar::trace_identity::TraceRuleIdentities::build(&grammar);
        let key_orig = identities
            .morph_rule(pg_grammar::model::MRuleId(orig_idx as u32))
            .key
            .clone();
        let key_dup = identities
            .morph_rule(pg_grammar::model::MRuleId(dup_idx as u32))
            .key
            .clone();
        assert_ne!(key_orig, key_dup);
        let grammar = std::sync::Arc::new(grammar);

        // Without ruleId, the duplicated MSA is rejected as ambiguous_identity.
        let ambiguous = crate::ops::test_support_ask::ask(
            &grammar,
            DEFAULT_GENERATION_WORK_CAP,
            "generate",
            &json!({
                "request": {
                    "schemaVersion": 1,
                    "root": {"entryGuid": root_entry, "msaGuid": root_msa},
                    "morphemes": [{"entryGuid": affix_entry, "msaGuid": affix_msa}],
                }
            }),
        );
        assert_eq!(ambiguous["type"], "error", "{ambiguous}");
        assert_eq!(ambiguous["code"], "ambiguous_identity", "{ambiguous}");

        // ruleId alone disambiguates cleanly for both rules.
        for key in [&key_orig, &key_dup] {
            let ok = crate::ops::test_support_ask::ask(
                &grammar,
                DEFAULT_GENERATION_WORK_CAP,
                "generate",
                &json!({
                    "request": {
                        "schemaVersion": 1,
                        "root": {"entryGuid": root_entry, "msaGuid": root_msa},
                        "morphemes": [{"ruleId": key}],
                    }
                }),
            );
            assert_eq!(ok["type"], "result", "{key}: {ok}");
            assert!(!ok["seeds"].as_array().unwrap().is_empty(), "{key}: {ok}");
        }

        // ruleId + matching entryGuid/msaGuid/msaClass succeeds and disambiguates.
        let matched = crate::ops::test_support_ask::ask(
            &grammar,
            DEFAULT_GENERATION_WORK_CAP,
            "generate",
            &json!({
                "request": {
                    "schemaVersion": 1,
                    "root": {"entryGuid": root_entry, "msaGuid": root_msa},
                    "morphemes": [{
                        "ruleId": key_dup,
                        "entryGuid": affix_entry,
                        "msaGuid": affix_msa,
                        "msaClass": "MoInflAffMsa",
                    }],
                }
            }),
        );
        assert_eq!(matched["type"], "result", "{matched}");

        // Mismatching entryGuid, msaGuid, or msaClass fails with rule_identity_mismatch.
        for bad_item in [
            json!({"ruleId": key_orig, "entryGuid": other_guid}),
            json!({"ruleId": key_orig, "msaGuid": other_guid}),
            json!({"ruleId": key_orig, "msaClass": "MoDerivAffMsa"}),
        ] {
            let err = crate::ops::test_support_ask::ask(
                &grammar,
                DEFAULT_GENERATION_WORK_CAP,
                "generate",
                &json!({
                    "request": {
                        "schemaVersion": 1,
                        "root": {"entryGuid": root_entry, "msaGuid": root_msa},
                        "morphemes": [bad_item],
                    }
                }),
            );
            assert_eq!(err["type"], "error", "{err}");
            assert_eq!(err["code"], "bad_request", "{err}");
            assert_eq!(err["reason"], "rule_identity_mismatch", "{err}");
        }

        // Unknown ruleId fails with unknown_rule.
        let unknown = crate::ops::test_support_ask::ask(
            &grammar,
            DEFAULT_GENERATION_WORK_CAP,
            "generate",
            &json!({
                "request": {
                    "schemaVersion": 1,
                    "root": {"entryGuid": root_entry, "msaGuid": root_msa},
                    "morphemes": [{"ruleId": "no-such-rule-key"}],
                }
            }),
        );
        assert_eq!(unknown["type"], "error", "{unknown}");
        assert_eq!(unknown["code"], "bad_request", "{unknown}");
        assert_eq!(unknown["reason"], "unknown_rule", "{unknown}");
    }

    fn load_clitic_kin_snapshot(with_compound_rule: bool) -> std::sync::Arc<Grammar> {
        let mut snapshot = pg_snapshot::Snapshot::from_json(include_str!(
            "../../../../../docs/divergences/evidence/071/kat-snapshot.json"
        ))
        .expect("kat snapshot parses");
        snapshot.phonology.rules.clear();
        let kin_pos = "00000000-0000-0000-0000-0000000000f0".to_string();
        let slot_nc = "00000000-0000-0000-0000-0000000000f1".to_string();
        let ws = |tag: &str, form: &str| {
            vec![pg_snapshot::WsForm {
                ws: tag.into(),
                form: form.into(),
            }]
        };
        let allo =
            |guid: &str, morph_type: pg_snapshot::MorphType, form: &str| pg_snapshot::Allomorph {
                guid: guid.into(),
                morph_type,
                is_abstract: false,
                forms: ws("fx", form),
                environments: Vec::new(),
                positions: Vec::new(),
                stem_name: None,
                inflection_classes: Vec::new(),
                ms_env_features: None,
                ms_env_part_of_speech: None,
                process: None,
            };
        let sense = |guid: &str, gloss: &str, msa: &str| {
            vec![pg_snapshot::Sense {
                guid: guid.into(),
                gloss: ws("en", gloss),
                definition: Vec::new(),
                msa: Some(msa.into()),
            }]
        };
        snapshot
            .morphology
            .parts_of_speech
            .push(pg_snapshot::PartOfSpeech {
                guid: kin_pos.clone(),
                name: "Kin".into(),
                abbreviation: "kin".into(),
                catalog_source_id: None,
                children: Vec::new(),
                inflection_classes: Vec::new(),
                default_inflection_class: None,
                inflectable_features: Vec::new(),
                stem_names: Vec::new(),
                affix_slots: vec![pg_snapshot::AffixSlot {
                    guid: slot_nc.clone(),
                    name: "NC".into(),
                    optional: false,
                }],
                affix_templates: vec![pg_snapshot::AffixTemplate {
                    guid: "00000000-0000-0000-0000-0000000000f2".into(),
                    name: "KinTemplate".into(),
                    disabled: false,
                    prefix_slots: vec![slot_nc.clone()],
                    suffix_slots: Vec::new(),
                    is_final: true,
                }],
            });
        let req = || pg_snapshot::CompoundConstituentRequirement {
            part_of_speech: Some(kin_pos.clone()),
            ..Default::default()
        };
        snapshot.morphology.compound_rules = with_compound_rule
            .then(|| pg_snapshot::CompoundRule::Endocentric {
                guid: "00000000-0000-0000-0000-0000000000f3".into(),
                name: "KinCompound".into(),
                disabled: false,
                head_last: false,
                left: req(),
                right: req(),
                overriding: pg_snapshot::CompoundOutcome::default(),
            })
            .into_iter()
            .collect();
        let stem_msa = |guid: &str, from: Vec<String>| pg_snapshot::Msa::Stem {
            guid: guid.into(),
            part_of_speech: Some(kin_pos.clone()),
            inflection_class: None,
            features: None,
            exception_features: Vec::new(),
            from_parts_of_speech: from,
            slots: Vec::new(),
        };
        snapshot.lexicon.entries.extend([
            pg_snapshot::LexEntry {
                guid: "00000000-0000-0000-0000-000000000100".into(),
                citation_form: ws("fx", "taka"),
                lexeme_morph_type: pg_snapshot::MorphType::Stem,
                allomorphs: vec![allo(
                    "00000000-0000-0000-0000-000000000101",
                    pg_snapshot::MorphType::Stem,
                    "taka",
                )],
                msas: vec![stem_msa("00000000-0000-0000-0000-000000000102", Vec::new())],
                senses: sense(
                    "00000000-0000-0000-0000-000000000103",
                    "kin-stem",
                    "00000000-0000-0000-0000-000000000102",
                ),
                entry_refs: Vec::new(),
            },
            pg_snapshot::LexEntry {
                guid: "00000000-0000-0000-0000-000000000110".into(),
                citation_form: ws("fx", "na-"),
                lexeme_morph_type: pg_snapshot::MorphType::Prefix,
                allomorphs: vec![allo(
                    "00000000-0000-0000-0000-000000000111",
                    pg_snapshot::MorphType::Prefix,
                    "na",
                )],
                msas: vec![pg_snapshot::Msa::Inflectional {
                    guid: "00000000-0000-0000-0000-000000000112".into(),
                    part_of_speech: Some(kin_pos.clone()),
                    slots: vec![slot_nc],
                    features: None,
                    exception_features: Vec::new(),
                }],
                senses: sense(
                    "00000000-0000-0000-0000-000000000113",
                    "NC",
                    "00000000-0000-0000-0000-000000000112",
                ),
                entry_refs: Vec::new(),
            },
            pg_snapshot::LexEntry {
                guid: "00000000-0000-0000-0000-000000000120".into(),
                citation_form: ws("fx", "=sa"),
                lexeme_morph_type: pg_snapshot::MorphType::Enclitic,
                allomorphs: vec![allo(
                    "00000000-0000-0000-0000-000000000121",
                    pg_snapshot::MorphType::Enclitic,
                    "sa",
                )],
                msas: vec![stem_msa(
                    "00000000-0000-0000-0000-000000000122",
                    vec![kin_pos],
                )],
                senses: sense(
                    "00000000-0000-0000-0000-000000000123",
                    "POSS.ENCL",
                    "00000000-0000-0000-0000-000000000122",
                ),
                entry_refs: Vec::new(),
            },
        ]);
        std::sync::Arc::new(
            pg_grammar::compile::test_support::compile_grammar(&snapshot)
                .expect("clitic kin snapshot compiles")
                .0,
        )
    }

    #[test]
    fn generate_promotes_dual_compiled_enclitic_without_compounding_rules() {
        let root_entry = "00000000-0000-0000-0000-000000000100";
        let root_msa = "00000000-0000-0000-0000-000000000102";
        let prefix_entry = "00000000-0000-0000-0000-000000000110";
        let prefix_msa = "00000000-0000-0000-0000-000000000112";
        let enclitic_entry = "00000000-0000-0000-0000-000000000120";
        let enclitic_msa = "00000000-0000-0000-0000-000000000122";
        let ask = |grammar: &std::sync::Arc<Grammar>, enclitic_item: Value| {
            crate::ops::test_support_ask::ask(
                grammar,
                DEFAULT_GENERATION_WORK_CAP,
                "generate",
                &json!({
                    "request": {
                        "schemaVersion": 1,
                        "root": {"entryGuid": root_entry, "msaGuid": root_msa},
                        "morphemes": [
                            enclitic_item,
                            {"entryGuid": prefix_entry, "msaGuid": prefix_msa},
                        ],
                    }
                }),
            )
        };

        let grammar = load_clitic_kin_snapshot(false);
        let identities = pg_grammar::trace_identity::TraceRuleIdentities::build(&grammar);
        let enclitic_mrid = grammar
            .mrules
            .iter()
            .position(|rule| {
                rule.morpheme().is_some_and(|m| {
                    let info = &grammar.morphemes[m.0 as usize];
                    info.owner
                        .as_ref()
                        .is_some_and(|o| o.entry_guid == enclitic_entry)
                        && info.source_msa_guid.as_deref() == Some(enclitic_msa)
                })
            })
            .expect("enclitic affix-process rule");
        let enclitic_rule_id = identities
            .morph_rule(pg_grammar::model::MRuleId(enclitic_mrid as u32))
            .key
            .clone();

        for (label, enclitic_item) in [
            (
                "omitted msaClass",
                json!({"entryGuid": enclitic_entry, "msaGuid": enclitic_msa}),
            ),
            (
                "explicit MoStemMsa",
                json!({"entryGuid": enclitic_entry, "msaGuid": enclitic_msa, "msaClass": "MoStemMsa"}),
            ),
            (
                "explicit ruleId",
                json!({"ruleId": enclitic_rule_id, "entryGuid": enclitic_entry, "msaGuid": enclitic_msa, "msaClass": "MoStemMsa"}),
            ),
        ] {
            let reply = ask(&grammar, enclitic_item);
            assert_eq!(reply["type"], "result", "{label}: {reply}");
            let seed = &reply["seeds"][0];
            assert_eq!(seed["allomorphs"][1]["role"], "rule", "{label}: {reply}");
            let surfaces: Vec<&str> = seed["surfaces"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s["surface"].as_str().unwrap())
                .collect();
            assert_eq!(surfaces, vec!["natakasa"], "{label}: {reply}");
        }

        let wrong_class = ask(
            &grammar,
            json!({"entryGuid": enclitic_entry, "msaGuid": enclitic_msa, "msaClass": "MoInflAffMsa"}),
        );
        assert_eq!(
            (wrong_class["type"].as_str(), wrong_class["code"].as_str()),
            (Some("error"), Some("msa_not_owned_by_entry")),
            "{wrong_class}"
        );

        let as_root = pg_parse::source_identity::resolve_fw_entry_msa(
            &grammar,
            enclitic_entry,
            enclitic_msa,
            pg_snapshot::FwClass::MoStemMsa,
        );
        assert!(as_root.is_ok(), "enclitic as root: {as_root:?}");

        let with_compound = load_clitic_kin_snapshot(true);
        let non_head = ask(
            &with_compound,
            json!({"entryGuid": enclitic_entry, "msaGuid": enclitic_msa}),
        );
        assert_eq!(non_head["type"], "result", "{non_head}");
        assert_eq!(
            non_head["seeds"][0]["allomorphs"][1]["role"], "nonHead",
            "{non_head}"
        );
    }
}
