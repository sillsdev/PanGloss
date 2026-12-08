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

/// What the engine was built from, `pangloss/<version>+<git revision or unknown>`: the `build` of `ready.engine`, whichever adapter serves.
pub const ENGINE_BUILD: &str = env!("PANGLOSS_BUILD_INFO");

/// The git revision of that build, or `unknown`.
pub const BUILD_REVISION: &str = env!("PANGLOSS_BUILD_REVISION");

pub mod envelope;
pub mod ops;
pub mod readings;
pub mod rich_trace;
#[cfg(feature = "schema")]
pub mod schema;
pub mod session;
pub mod trace_render;
mod wire;

pub use envelope::{
    Answer, AnswerBody, Bye, CallCtx, CancelToken, ErrorBody, ErrorCode, Limits, Op, OpRequest,
    Request, Response, SCHEMA, SCHEMA_VERSION,
};
pub use session::{
    Direction, Engine, GrammarIdParts, GrammarSource, LoadReport, LoadTiming, Ready, Session,
    WritingSystemEntry, WritingSystems,
};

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
pub fn handle(session: &Session, request: Request, ctx: &CallCtx<'_>) -> Response {
    let id = request.id;
    let panicked = request.op.panic_message();
    let outcome = catch_unwind(AssertUnwindSafe(|| match request.op {
        Op::Parse(parse) => ops::parse::run(session, parse, ctx).map(AnswerBody::Parse),
        Op::Generate(generate) => ops::generate::run(session, &generate).map(AnswerBody::Generate),
        Op::Inventory(inventory) => {
            ops::inventory::run(session, &inventory).map(AnswerBody::Inventory)
        }
        Op::Match(matching) => ops::match_::run(session, &matching).map(AnswerBody::Match),
        Op::Effects(effects) => ops::effects::run(session, &effects).map(AnswerBody::Effects),
        Op::Segment(segment) => ops::segment::run(session, &segment).map(AnswerBody::Segment),
    }));
    match outcome {
        Ok(Ok(body)) => Response::Result(Answer {
            id,
            grammar_id: Some(session.grammar_id().to_string()),
            config_hash: Some(session.config_hash().to_string()),
            body,
        }),
        Ok(Err(error)) => Response::Error(error.with_id(id)),
        Err(_) => Response::Error(ErrorBody::new(ErrorCode::Internal, panicked).with_id(id)),
    }
}
