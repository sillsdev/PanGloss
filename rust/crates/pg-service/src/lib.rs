//! The PanGloss service contract: one `Request` enum, one `Response` enum and one [`handle`].
//!
//! Adapters (`pangloss serve` today; wasm and the C ABI later) own bytes and processes: framing, threads, process
//! lifetime. Everything else, from request field checks to refusal rules to the `ready` content, lives here, so a
//! host sees one behaviour whichever adapter it talks to. The core never reads a file: the adapter hands it text or
//! an already compiled `Grammar`, and the [`Session`] it opens owns the grammar, the parser and the identity.
//!
//! Adding a capability means a new [`Op`] variant or a new field on an existing one, named for what it folds into;
//! nothing is registered anywhere else. The JSON Schema in `docs/formats/pangloss-service.schema.json` is generated
//! from these types (`tests/schema_drift.rs`), so schema and code cannot disagree.

/// The stack of a thread that runs a heavy parse or a screen build: the cascade recurses to the depth of a word's unapplication chain, past the default thread stack.
pub const WORKER_STACK_BYTES: usize = 1 << 30;

/// What the engine was built from, `pangloss/<version>+<source digest or unknown>`: the `build` of `ready.engine`, whichever adapter serves.
pub const ENGINE_BUILD: &str = env!("PANGLOSS_BUILD_INFO");

/// The digest of the `rust/` sources of that build, or `unknown`; a commit that changes no source does not change it, so it does not rebuild the engine (#1230).
pub const BUILD_REVISION: &str = env!("PANGLOSS_BUILD_REVISION");

/// What tells this engine from another: the build id, and with it the running program's hash when the id ends in `+unknown`. `None` when that hash cannot be read.
pub fn engine_identity() -> Option<&'static str> {
    static IDENTITY: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    IDENTITY
        .get_or_init(|| {
            if BUILD_REVISION != "unknown" {
                return Some(ENGINE_BUILD.to_string());
            }
            let program = program_sha256().ok()?;
            Some(format!("{ENGINE_BUILD}:{program}"))
        })
        .as_deref()
}

/// SHA-256 of the running program file, hashed once per process: what tells apart builds that `ENGINE_BUILD` cannot. It covers code linked into the executable, not a library the process loaded.
pub fn program_sha256() -> Result<&'static str, &'static str> {
    use sha2::Digest;
    static DIGEST: std::sync::OnceLock<Result<String, String>> = std::sync::OnceLock::new();
    DIGEST
        .get_or_init(|| {
            // On Linux this opens the program that is running, even after a rebuild has replaced its file.
            let path = if cfg!(target_os = "linux") {
                std::path::PathBuf::from("/proc/self/exe")
            } else {
                std::env::current_exe()
                    .map_err(|e| format!("cannot locate the running program: {e}"))?
            };
            let bytes = std::fs::read(&path)
                .map_err(|e| format!("cannot read the running program {}: {e}", path.display()))?;
            Ok(sha2::Sha256::digest(&bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect())
        })
        .as_deref()
        .map_err(String::as_str)
}

#[cfg(test)]
extern crate self as pg_service;
#[cfg(test)]
#[path = "../tests/harnesses/all.rs"]
mod integration;

pub mod bounds;
mod candidates;
pub mod cost_table;
mod edit_metric;
pub mod envelope;
pub mod feature_abbr;
pub mod fieldworks_dic;
mod grammar_runtime;
mod held_word_lists;
pub mod host_inputs;
mod morpheme_index;
pub mod morpheme_stats;
pub mod non_word_rules;
pub mod ops;
mod pack_guid_table;
pub mod pack_payload;
mod predict_cache;
pub mod ranking;
pub mod readings;
pub mod resource_profile;
mod response_cache;
pub mod rich_trace;
#[cfg(feature = "schema")]
pub mod schema;
pub mod screen;
mod script;
pub mod second_chance_cache;
pub mod session;
mod session_slot;
mod spelling_marks;
mod spelling_overlay;
pub mod stop;
mod suggest_cache;
pub mod suggest_weights;
pub mod text_policy;
mod toml_doc;
mod toml_patch;
pub mod trace_render;
pub mod translation;
pub mod translation_diff;
pub mod verdict;
mod verdict_cache;
mod verdict_invalidation;
mod wire;
mod word_lists;
mod word_lists_patch;
mod workspace_overlay;

pub use bounds::{
    with_external_cancel, Bounds, CallCtx, CancelState, CancelToken, Inflight, PartialSink,
};
pub use envelope::{
    Answer, AnswerBody, Bye, CancelAnswer, CancelRequest, ErrorBody, ErrorCode, Limits, Op,
    OpRequest, Request, Response, SCHEMA, SCHEMA_VERSION,
};
pub use feature_abbr::{
    FeatureAbbreviations, GrammarFeatureAbbreviation, StandardFeatureAbbreviation,
};
pub use held_word_lists::HeldWordLists;
pub use host_inputs::{load_dictionary_pack, refuse_conflicting_text_policies};
pub use morpheme_stats::{
    canonical_stats_sha256, canonical_word_counts_sha256, decode_pack_morpheme_stats,
    encode_pack_morpheme_stats, encode_pack_morpheme_stats_with_words, inventory_digest_of,
    DocumentStatsLimits, PackMorphemeStats, PackMorphemeStatsSource, TrainingCountsOrigin,
    TrainingCountsReport, TrainingCountsSource, TrainingCountsStatus, TrainingMismatch,
    PACK_STATS_SCHEMA, PACK_STATS_SCHEMA_VERSION, PACK_STATS_SCHEMA_VERSION_V2,
};
pub use non_word_rules::{
    match_non_word, NonWordEvidence, NonWordMatch, NonWordRuleId, NonWordRules,
};
pub use pack_guid_table::intern_pack_guids;
pub use pack_payload::{
    attach_pack_bundle_to_session, build_pack_metadata, decode_pack_bundle, encode_pack_metadata,
    encode_runtime_payload, EncodedRuntime, LoadedPackBundle, PackMetadata, PackPayloadError,
    RuntimePayload, PACK_METADATA_VERSION, RUNTIME_PAYLOAD_FORMAT_VERSION,
    SUPPORTED_RUNTIME_PAYLOAD_FORMATS,
};
pub use pg_analyzer::DictionaryPack;
pub use pg_parse::UnsegmentableAt;
#[cfg(feature = "morphlm")]
pub use ranking::{
    morphlm_grammar_hash, morphlm_vocab_hash, verify_morphlm_bytes, MorphLmRuntime, MorphLmScorer,
};
pub use ranking::{MorphLmReport, MorphLmStatus};
pub use resource_profile::{EngineTarget, ResourceProfile};
pub use script::{EncodingDefect, EncodingDefectKind, ForeignLetter, ScriptChange, ScriptFix};
pub use second_chance_cache::{CacheLimits, CacheStats};
pub use session::{
    check_dictionary_clash, check_grammar_loadable, compute_bound_languages, DictionaryEntry,
    Direction, Engine, FailedGrammarEntry, GrammarEntry, GrammarIdParts, GrammarInput,
    GrammarSource, LoadReport, LoadTiming, Ready, Session, Source, SuggestStaging,
    WritingSystemEntry, WritingSystems,
};
pub use spelling_marks::{
    MarksDocument, MarksProvenance, Sources, SpellingMarks, SpellingMarksEntry, MARKS_FORMAT,
};
pub use spelling_overlay::SpellingMark;
pub use stop::StopReason;
pub use text_policy::{
    ContactLanguagesPolicy, ContactLanguagesProvenance, EffectiveTextPolicy, EquivalenceRule,
    NormalizationPolicy, NormalizationProvenance, PackPolicyInfo, PackPolicyProvenance,
    PolicyCasePolicy, PolicyOrigin, SegmentationPolicy, SegmentationProvenance, TextPolicyDelta,
    TextPolicyProvenance, TextPolicySnapshot, TextPolicyValidationError,
    UnicodeNormalizationPolicy, MAX_EQUIVALENCES, MAX_LIST_ENTRIES, MAX_TEXT_POLICY_BYTES,
    TEXT_POLICY_FORMAT,
};
pub use verdict::{OfficialOutcome, Status, WordVerdict};
pub use word_lists::{WordListsDocument, WORD_LISTS_FORMAT};

use std::panic::{catch_unwind, AssertUnwindSafe};

/// Answers one request line; a line that is not a valid request is the refusal `Request::from_line` names.
pub fn handle_line(session: &Session, line: &str, ctx: &CallCtx<'_>) -> Response {
    match Request::from_line(line) {
        Ok(request) => handle(session, request, ctx),
        Err(refused) => *refused,
    }
}

/// Answers one request. Every refusal, error and non-answer is a [`Response`]; nothing here panics out, because a
/// panic in an op is caught once, here, and becomes an `internal` error.
///
/// Bounds and cancel are applied here, to every op alike: the request's `maxWork`, `wordTimeoutMs` and `maxMemMib` are checked against the session's
/// ceilings, the request is registered under its `id` so a `cancel` can name it, and the op runs under both. An op
/// that stops early says why with a [`StopReason`].
pub fn handle(session: &Session, request: Request, ctx: &CallCtx<'_>) -> Response {
    handle_framed(session, request, ctx, None)
}

/// [`handle`] for a caller that takes a request's `partial` frames: `on_partial` is called, on the calling thread or a
/// timer thread and always before this returns, with each `Response::Partial` the op sends, and the return value is the final response. With
/// `None` this is `handle`, and a request that asks for a partial frame is answered by its final one alone.
pub fn handle_framed(
    session: &Session,
    request: Request,
    ctx: &CallCtx<'_>,
    on_partial: Option<Box<dyn Fn(Response) + Send + Sync>>,
) -> Response {
    let sink = on_partial.map(|send| {
        let (id, grammar_id, config_hash) = (
            request.id.clone(),
            session.grammar_id().to_string(),
            session.config_hash().to_string(),
        );
        PartialSink::new(move |body| {
            send(Response::Partial(Answer {
                id: id.clone(),
                grammar_id: Some(grammar_id.clone()),
                config_hash: Some(config_hash.clone()),
                body,
            }));
        })
    });
    let limits = request.limits();
    let id = request.id;
    let panicked = request.op.panic_message();
    #[cfg(not(target_arch = "wasm32"))]
    if matches!(request.op, Op::Screen(_)) && !session.screen_enabled() {
        let refusal = ErrorBody::new(ErrorCode::UnknownOp, "unknown op: screen");
        return Response::Error(refusal.with_id(id));
    }
    if let Op::Cancel(cancel) = request.op {
        if limits.is_some() {
            let refusal = ErrorBody::new(ErrorCode::BadRequest, "\"cancel\" takes no bounds");
            return Response::Error(refusal.with_id(id));
        }
        let state = session.inflight().cancel(&cancel.target);
        return answer(
            session,
            id,
            AnswerBody::Cancel(CancelAnswer {
                target: cancel.target,
                state,
            }),
        );
    }
    let work_ceiling = request.op.work_ceiling();
    let outcome = bounded(
        session,
        &id,
        (limits.as_ref(), work_ceiling),
        ctx,
        panicked,
        sink,
        |bounds| request.op.dispatch(session, bounds),
    );
    match outcome {
        Ok((slot, body)) => answer_for(session, slot, id, body),
        Err(error) => Response::Error(error.with_id(id)),
    }
}

/// [`handle`] for a `parse` whose caller lays the output out itself: the same registration under `id`, bounds, cancel
/// and panic catch, and the [`ops::parse::ParseParts`] before they are serialized.
pub fn handle_parse(
    session: &Session,
    id: &str,
    request: ops::parse::ParseRequest,
    limits: Option<Limits>,
    ctx: &CallCtx<'_>,
) -> Result<ops::parse::ParseParts, ErrorBody> {
    bounded(
        session,
        id,
        (limits.as_ref(), None),
        ctx,
        ops::parse::PANICKED,
        None,
        |bounds| ops::parse::run(session, request, bounds),
    )
    .map_err(|error| error.with_id(id.to_string()))
}

/// [`handle_parse`] with the rule-trace tree rendered as indented text (for `pangloss parse --trace`).
pub fn handle_parse_text_trace(
    session: &Session,
    id: &str,
    request: ops::parse::ParseRequest,
    limits: Option<Limits>,
    ctx: &CallCtx<'_>,
) -> Result<ops::parse::ParseParts, ErrorBody> {
    bounded(
        session,
        id,
        (limits.as_ref(), None),
        ctx,
        ops::parse::PANICKED,
        None,
        |bounds| ops::parse::run_text_trace(session, request, bounds),
    )
    .map_err(|error| error.with_id(id.to_string()))
}

/// Runs `op` registered under `id`, within the session's ceilings, with a panic turned into an `internal` error.
fn bounded<T>(
    session: &Session,
    id: &str,
    (limits, work_ceiling): (Option<&Limits>, Option<u64>),
    ctx: &CallCtx<'_>,
    panicked: &'static str,
    sink: Option<PartialSink>,
    op: impl FnOnce(&Bounds) -> Result<T, ErrorBody>,
) -> Result<T, ErrorBody> {
    let Some(_flight) = session.inflight().begin(id, ctx.cancel) else {
        return Err(ErrorBody::new(
            ErrorCode::BadRequest,
            format!("a request with id {id:?} is already running"),
        ));
    };
    let bounds = Bounds::of_session(session, limits, work_ceiling, ctx.cancel)?
        .with_marks(ctx.marks)
        .with_lists(session.word_lists())
        .with_text_policies(session.text_policies())
        .with_partial(sink);
    match catch_unwind(AssertUnwindSafe(|| op(&bounds))) {
        Ok(result) => result,
        Err(_) => Err(ErrorBody::new(ErrorCode::Internal, panicked)),
    }
}

fn answer(session: &Session, id: String, body: AnswerBody) -> Response {
    answer_for(session, 0, id, body)
}

fn answer_for(session: &Session, slot_idx: usize, id: String, body: AnswerBody) -> Response {
    Response::Result(Answer {
        id,
        grammar_id: Some(session.grammar_id_of(slot_idx).to_string()),
        config_hash: Some(session.config_hash().to_string()),
        body,
    })
}
