//! The PanGloss service contract: one `Request` enum, one `Response` enum and one [`handle`].
//!
//! Adapters (`pangloss serve` today; wasm and the C ABI later) own bytes and processes: framing, threads, process
//! lifetime. Everything else, from request field checks to refusal rules to the `ready` content, lives here, so a
//! host sees one behaviour whichever adapter it talks to. The core never reads a file: the adapter hands it text or
//! an already compiled `Grammar`, and the [`Session`] it opens owns the grammar, the parser and the identity.
//!
//! Adding a capability means a new [`Op`] variant or a new field on an existing one, named for what it folds into;
//! nothing is registered anywhere else. The JSON Schema in `docs/formats/pangloss-service.schema.json` is generated
//! from these types (`examples/gen_schema.rs`), so schema and code cannot disagree.

/// The stack of a thread that runs a heavy parse or a screen build: the cascade recurses to the depth of a word's unapplication chain, past the default thread stack.
pub const WORKER_STACK_BYTES: usize = 1 << 30;

/// What the engine was built from, `pangloss/<version>+<source digest or unknown>`: the `build` of `ready.engine`, whichever adapter serves.
pub const ENGINE_BUILD: &str = env!("PANGLOSS_BUILD_INFO");

/// The digest of the `rust/` sources of that build, or `unknown`; a commit that changes no source does not change it, so it does not rebuild the engine (#1230).
pub const BUILD_REVISION: &str = env!("PANGLOSS_BUILD_REVISION");

pub mod bounds;
mod candidates;
pub mod cost_table;
pub mod envelope;
pub mod feature_abbr;
pub mod fieldworks_dic;
mod grammar_runtime;
mod held_word_lists;
pub mod morpheme_stats;
pub mod non_word_rules;
pub mod ops;
pub mod pack_payload;
pub mod ranking;
pub mod readings;
pub mod resource_profile;
pub mod rich_trace;
#[cfg(feature = "schema")]
pub mod schema;
#[cfg(feature = "screen-runtime")]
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
pub mod trace_render;
pub mod verdict;
mod verdict_cache;
mod wire;
mod word_lists;
mod workspace_overlay;

pub use bounds::{Bounds, CallCtx, CancelState, CancelToken, Inflight, PartialSink};
pub use envelope::{
    Answer, AnswerBody, Bye, CancelAnswer, CancelRequest, ErrorBody, ErrorCode, Limits, Op,
    OpRequest, Request, Response, SCHEMA, SCHEMA_VERSION,
};
pub use feature_abbr::{
    FeatureAbbreviations, GrammarFeatureAbbreviation, StandardFeatureAbbreviation,
};
pub use held_word_lists::HeldWordLists;
pub use morpheme_stats::DocumentStatsLimits;
pub use non_word_rules::{
    match_non_word, NonWordEvidence, NonWordMatch, NonWordRuleId, NonWordRules,
};
pub use pack_payload::{
    attach_pack_bundle_to_session, build_pack_metadata, decode_pack_bundle, encode_pack_metadata,
    encode_runtime_payload, EncodedRuntime, LoadedPackBundle, PackMetadata, PackPayloadError,
    RuntimePayload, PACK_METADATA_VERSION, RUNTIME_PAYLOAD_FORMAT_VERSION,
};
pub use pg_parse::UnsegmentableAt;
pub use resource_profile::{EngineTarget, ResourceProfile};
pub use script::{EncodingDefect, EncodingDefectKind, ForeignLetter, ScriptChange, ScriptFix};
pub use second_chance_cache::{CacheLimits, CacheStats};
pub use session::{
    DictionaryEntry, Direction, Engine, GrammarEntry, GrammarIdParts, GrammarInput, GrammarSource,
    LoadReport, LoadTiming, Ready, Session, Source, SuggestStaging, WritingSystemEntry,
    WritingSystems,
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
    TextPolicyProvenance, TextPolicySnapshot, UnicodeNormalizationPolicy, MAX_EQUIVALENCES,
    MAX_LIST_ENTRIES, MAX_TEXT_POLICY_BYTES, TEXT_POLICY_FORMAT,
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
        |bounds| match request.op {
            Op::Parse(parse) => {
                let slot = session
                    .resolve_grammar(parse.language.as_deref(), parse.grammar_id.as_deref())?;
                ops::parse::run_slot(session, slot, parse, bounds)
                    .and_then(ops::parse::ParseParts::into_answer)
                    .map(|body| (slot, AnswerBody::Parse(body)))
            }
            Op::Generate(generate) => {
                let slot = session.resolve_grammar(
                    generate.language.as_deref(),
                    generate.grammar_id.as_deref(),
                )?;
                ops::generate::run_slot(session, slot, &generate, bounds)
                    .map(|body| (slot, AnswerBody::Generate(body)))
            }
            Op::Inventory(inventory) => {
                let slot = session.resolve_grammar(
                    inventory.language.as_deref(),
                    inventory.grammar_id.as_deref(),
                )?;
                ops::inventory::run_slot(session, slot, &inventory, bounds)
                    .map(|body| (slot, AnswerBody::Inventory(body)))
            }
            Op::Match(matching) => {
                let slot = session.resolve_grammar(
                    matching.language.as_deref(),
                    matching.grammar_id.as_deref(),
                )?;
                ops::match_::run_slot(session, slot, &matching, bounds)
                    .map(|body| (slot, AnswerBody::Match(body)))
            }
            Op::Effects(effects) => {
                let slot = session
                    .resolve_grammar(effects.language.as_deref(), effects.grammar_id.as_deref())?;
                ops::effects::run_slot(session, slot, &effects, bounds)
                    .map(|body| (slot, AnswerBody::Effects(body)))
            }
            Op::Segment(segment) => ops::segment::run(session, &segment, bounds)
                .map(|body| (0, AnswerBody::Segment(body))),
            Op::Check(check) => {
                ops::check::run(session, &check, bounds).map(|body| (0, AnswerBody::Check(body)))
            }
            Op::Classify(classify) => ops::classify::run(session, &classify, bounds)
                .map(|body| (0, AnswerBody::Classify(body))),
            Op::Suggest(suggest) => ops::suggest::run(session, &suggest, bounds)
                .map(|body| (0, AnswerBody::Suggest(body))),
            Op::Templates(templates) => {
                let slot = session.resolve_grammar(
                    templates.language.as_deref(),
                    templates.grammar_id.as_deref(),
                )?;
                ops::templates::run_slot(session, slot, &templates, bounds)
                    .map(|body| (slot, AnswerBody::Templates(body)))
            }
            Op::Stems(stems) => {
                let slot = session
                    .resolve_grammar(stems.language.as_deref(), stems.grammar_id.as_deref())?;
                ops::stems::run_slot(session, slot, &stems, bounds)
                    .map(|body| (slot, AnswerBody::Stems(body)))
            }
            Op::Lexicon(lexicon) => {
                let slot = session
                    .resolve_grammar(lexicon.language.as_deref(), lexicon.grammar_id.as_deref())?;
                ops::lexicon::run_slot(session, slot, &lexicon, bounds)
                    .map(|body| (slot, AnswerBody::Lexicon(body)))
            }
            Op::LexiconSearch(search) => {
                let slot = session
                    .resolve_grammar(search.language.as_deref(), search.grammar_id.as_deref())?;
                ops::lexicon_search::run_slot(session, slot, &search, bounds)
                    .map(|answer| (slot, AnswerBody::LexiconSearch(Box::new(answer))))
            }
            Op::WordLists(lists) => ops::word_lists::run(session, &lists, bounds)
                .map(|body| (0, AnswerBody::WordLists(body))),
            Op::TextPolicy(tp) => ops::text_policy::run(session, &tp, bounds)
                .map(|answer| (0, AnswerBody::TextPolicy(Box::new(answer)))),
            Op::MorphemeStats(stats) => {
                let slot = session
                    .resolve_grammar(stats.language.as_deref(), stats.grammar_id.as_deref())?;
                ops::morpheme_stats::run_slot(session, slot, &stats, bounds)
                    .map(|body| (slot, AnswerBody::MorphemeStats(body)))
            }
            Op::DocumentStats(doc_stats) => {
                let slot = session.resolve_document_grammar(
                    &doc_stats.document_id,
                    doc_stats.language.as_deref(),
                    doc_stats.grammar_id.as_deref(),
                )?;
                ops::document_stats::run_slot(session, slot, &doc_stats, bounds)
                    .map(|answer| (slot, AnswerBody::DocumentStats(Box::new(answer))))
            }
            #[cfg(feature = "screen")]
            Op::Screen(screen) => {
                let slot = session
                    .resolve_grammar(screen.language.as_deref(), screen.grammar_id.as_deref())?;
                ops::screen::run_slot(session, slot, &screen, bounds)
                    .map(|body| (slot, AnswerBody::Screen(body)))
            }
            #[cfg(feature = "keyboard")]
            Op::KeyboardCostTable(keyboard) => ops::keyboard::answer(&keyboard)
                .map(|answer| (0, AnswerBody::KeyboardCostTable(Box::new(answer)))),
            Op::Cancel(_) => unreachable!("answered above"),
        },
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
        .with_text_policy(session.text_policy())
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
