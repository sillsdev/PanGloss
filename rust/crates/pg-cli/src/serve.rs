#![allow(clippy::print_stderr, clippy::disallowed_methods)]
//! `pangloss serve`: the adapter for `pg-service`; protocol in `docs/formats/serve-protocol.md`.

use std::io::{BufRead, Read, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use pg_grammar::model::Grammar;
use pg_parse::Morpher;
use pg_service::{
    CallCtx, CancelToken, Engine, ErrorBody, ErrorCode, Limits, LoadInfo, LoadTiming, Request,
    Response, Session,
};
use pg_stats::WorkCap;
use serde_json::{json, Map, Value};

/// The ops still answered in this file, until each moves into `pg-service`. The list only shrinks: a test pins it.
pub(crate) const LEGACY_OPS: &[&str] = &["generate", "inventory", "match", "effects"];

/// Wall-clock milliseconds of the snapshot read (json) or fwdata import, recorded by the grammar loader for `--timing`.
pub(crate) static IMPORT_MS: AtomicU64 = AtomicU64::new(0);
/// Wall-clock milliseconds of grammar compilation, recorded by the grammar loader for `--timing`.
pub(crate) static COMPILE_MS: AtomicU64 = AtomicU64::new(0);

/// Stores the elapsed milliseconds since `since` into `slot`.
pub(crate) fn record_ms(slot: &AtomicU64, since: Instant) {
    slot.store(since.elapsed().as_millis() as u64, Ordering::Relaxed);
}

pub(crate) struct ServeArgs {
    project: String,
    work_cap: WorkCap,
    word_mem_cap: Option<usize>,
    redundant_deletions_arg: Option<bool>,
    word_timeout: Option<Duration>,
    guess_arg: Option<bool>,
    timing: bool,
}

pub(crate) fn parse_args(args: &[String]) -> Result<ServeArgs, String> {
    let cli = crate::cli_args::parse("serve", args)?;
    let mut project = None;
    let mut work_cap = crate::DEFAULT_WORK_CAP;
    let mut word_mem_cap = Some(pg_parse::morpher::DEFAULT_WORD_MEM_CAP_BYTES);
    let mut word_timeout = None;
    let mut guess_arg = None;
    let mut redundant_deletions_arg = None;
    let mut timing = false;
    for flag in cli.flags() {
        let value = flag.value.as_deref().unwrap_or_default();
        match flag.name {
            "--project" => project = Some(value.to_string()),
            "--guess" => guess_arg = cli.boolean("--guess"),
            "--remove-redundant-deletion-unapplications" => {
                redundant_deletions_arg = cli.boolean("--remove-redundant-deletion-unapplications");
            }
            "--timing" => timing = true,
            "--work-cap" => work_cap = crate::parse_work_cap(value)?,
            "--word-mem-cap-mib" => word_mem_cap = crate::parse_word_mem_cap(value)?,
            "--word-timeout-ms" => {
                word_timeout = Some(Duration::from_millis(value.parse::<u64>().map_err(
                    |_| crate::cli_error::usage("--word-timeout-ms must be an integer"),
                )?));
            }
            other => unreachable!("serve declares no flag {other}"),
        }
    }
    Ok(ServeArgs {
        project: project.ok_or_else(|| crate::cli_args::usage("--project <path> is required"))?,
        work_cap,
        word_mem_cap,
        redundant_deletions_arg,
        word_timeout,
        guess_arg,
        timing,
    })
}

/// Writes one protocol line and flushes; an `Err` means the host closed stdout.
fn emit<T: serde::Serialize>(value: &T) -> std::io::Result<()> {
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    serde_json::to_writer(&mut out, value)?;
    out.write_all(b"\n")?;
    out.flush()
}

fn fatal(code: &str, message: &str) -> ExitCode {
    let _ = emit(&json!({"type": "fatal", "code": code, "message": message}));
    ExitCode::from(crate::cli_error::CliError::new(code, message).exit_status())
}

pub(crate) fn run_serve(args: &[String]) -> ExitCode {
    let parsed = match parse_args(args) {
        Ok(p) => p,
        Err(e) => {
            let error = crate::cli_error::CliError::from_text(&e);
            eprintln!("{}", error.stderr_text("serve"));
            return fatal(&error.code, &error.message);
        }
    };
    let load_started = Instant::now();
    let (grammar, warnings, metadata) = match crate::load_grammar_for_serve(&parsed.project) {
        Ok(loaded) => loaded,
        Err(e) => {
            let error = crate::cli_error::CliError::from_text(&e);
            eprintln!("{}", error.stderr_text("serve"));
            return fatal(crate::cli_error::GRAMMAR_LOAD_FAILED, &error.message);
        }
    };
    crate::grammar_health::echo_load_warnings(&warnings);
    let diagnostics = crate::grammar_health::load_diagnostics(&warnings);
    let morpher = crate::with_guess_override(
        crate::with_redundant_deletions_override(
            Morpher::new(&grammar, parsed.work_cap.as_morpher_cap())
                .with_word_mem_cap(parsed.word_mem_cap)
                .with_word_timeout(parsed.word_timeout),
            parsed.redundant_deletions_arg,
        ),
        parsed.guess_arg,
    );
    let load_ms = load_started.elapsed().as_millis() as u64;

    let ceilings = Limits {
        work_steps: (parsed.work_cap.as_morpher_cap() != usize::MAX)
            .then(|| parsed.work_cap.as_morpher_cap() as u64),
        time_ms: parsed.word_timeout.map(|t| t.as_millis() as u64),
        mem_mib: parsed
            .word_mem_cap
            .map(|bytes| (bytes / (1024 * 1024)) as u64),
    };
    let session = Session::new(
        &grammar,
        &morpher,
        LoadInfo {
            load_ms,
            diagnostics: serde_json::to_value(&diagnostics).expect("diagnostics serialize"),
            timing: parsed.timing.then(|| LoadTiming {
                import_ms: IMPORT_MS.load(Ordering::Relaxed),
                compile_ms: COMPILE_MS.load(Ordering::Relaxed),
            }),
            engine: Engine {
                version: env!("CARGO_PKG_VERSION").to_string(),
                build: crate::build_info::embedded_build_info().to_string(),
            },
            metadata,
            guess: parsed.guess_arg == Some(true),
            ceilings,
        },
    );
    let mut ready = session.ready();
    ready
        .capabilities
        .extend(LEGACY_OPS.iter().map(|op| (*op).to_string()));
    if emit(&ready).is_err() {
        return ExitCode::FAILURE;
    }

    let ctx = Context {
        grammar: &grammar,
        morpher: &morpher,
    };
    let requests = spawn_reader();
    loop {
        let Ok(item) = requests.recv() else {
            return ExitCode::SUCCESS;
        };
        let (response, stop) = match item {
            Framed::Line(buf) => match std::str::from_utf8(&buf) {
                Ok(line) if line.trim().is_empty() => continue,
                Ok(line) => handle_line(&ctx, &session, line.trim()),
                Err(_) => (
                    refusal(ErrorCode::MalformedJson, "request line is not valid UTF-8"),
                    false,
                ),
            },
            Framed::TooLarge => (
                refusal(
                    ErrorCode::RequestTooLarge,
                    &format!("request line exceeds {MAX_REQUEST_BYTES} bytes"),
                ),
                false,
            ),
        };
        if emit(&response).is_err() {
            return ExitCode::FAILURE;
        }
        if stop {
            return ExitCode::SUCCESS;
        }
    }
}

/// The longest accepted request line, newline excluded.
pub(crate) const MAX_REQUEST_BYTES: usize = 1 << 20;

enum Framed {
    Line(Vec<u8>),
    TooLarge,
}

/// Reads stdin on its own thread so requests queue while a parse runs. At EOF the thread ends and drops the channel; the server answers every request already read, then exits 0.
fn spawn_reader() -> std::sync::mpsc::Receiver<Framed> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("serve-stdin".into())
        .spawn(move || {
            let stdin = std::io::stdin();
            let mut input = stdin.lock();
            let mut buf = Vec::new();
            loop {
                buf.clear();
                let read = (&mut input)
                    .take(MAX_REQUEST_BYTES as u64 + 2)
                    .read_until(b'\n', &mut buf);
                match read {
                    Ok(0) => return,
                    Ok(_) => {}
                    Err(e) => {
                        eprintln!("pangloss serve: read stdin: {e}");
                        std::process::exit(1);
                    }
                }
                let terminated = buf.last() == Some(&b'\n');
                let body_len = buf.len() - usize::from(terminated);
                let item = if body_len > MAX_REQUEST_BYTES {
                    let mut ended = terminated;
                    while !ended {
                        buf.clear();
                        match (&mut input).take(1 << 16).read_until(b'\n', &mut buf) {
                            Ok(0) | Err(_) => return,
                            Ok(_) => ended = buf.last() == Some(&b'\n'),
                        }
                    }
                    Framed::TooLarge
                } else {
                    Framed::Line(std::mem::take(&mut buf))
                };
                if tx.send(item).is_err() {
                    return;
                }
            }
        })
        .expect("spawn serve stdin reader");
    rx
}

/// What the ops still answered here need: the grammar and its parser.
struct Context<'a> {
    grammar: &'a Grammar,
    morpher: &'a Morpher<'a>,
}

/// An `error` line for a failure of the framing, which has no request to answer.
fn refusal(code: ErrorCode, message: &str) -> Value {
    serde_json::to_value(Response::Error(ErrorBody::new(code, message)))
        .expect("an error body serializes")
}

pub(crate) fn error_response(id: &Value, code: &str, message: &str) -> Value {
    json!({"id": id, "type": "error", "code": code, "message": message})
}

/// Reads one request line into its string `id` and its object. `Err` is the error response line for a malformed, non-object or id-less line.
pub(crate) fn request_envelope(line: &str) -> Result<(Value, Map<String, Value>), Value> {
    let request: Value = serde_json::from_str(line)
        .map_err(|e| error_response(&Value::Null, "malformed_json", &e.to_string()))?;
    let Value::Object(object) = request else {
        return Err(error_response(
            &Value::Null,
            "bad_request",
            "request must be a JSON object",
        ));
    };
    match object.get("id") {
        Some(Value::String(s)) => Ok((Value::String(s.clone()), object)),
        Some(_) => Err(error_response(
            &Value::Null,
            "bad_request",
            "\"id\" must be a string",
        )),
        None => Err(error_response(
            &Value::Null,
            "bad_request",
            "\"id\" is required",
        )),
    }
}

/// Runs one `generate` request object and returns its response line: the op's result with `id`, `type` and `op` set, or an error line.
pub(crate) fn generate_response(
    grammar: &Grammar,
    morpher: &Morpher<'_>,
    id: Value,
    object: &Map<String, Value>,
    default_attested: Option<&crate::serve_generate::AttestedSet>,
) -> Value {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        crate::serve_generate::run(grammar, morpher, object, default_attested)
    }));
    match outcome {
        Ok(Ok(mut result)) => {
            result["id"] = id;
            result["type"] = json!("result");
            result["op"] = json!("generate");
            result
        }
        Ok(Err((code, message))) => error_response(&id, code, &message),
        Err(_) => error_response(&id, "internal", "generator panicked; see stderr"),
    }
}

/// The `op` of a request line, when the line is JSON with a string `op`; anything else is the core's to refuse.
fn peek_op(line: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Peek {
        op: Option<Value>,
    }
    let peek: Peek = serde_json::from_str(line).ok()?;
    peek.op?.as_str().map(str::to_string)
}

/// Returns the response line and whether the process should exit after writing it.
fn handle_line(ctx: &Context, session: &Session, line: &str) -> (Value, bool) {
    match peek_op(line).as_deref() {
        Some(op) if op == "shutdown" || LEGACY_OPS.contains(&op) => handle_legacy(ctx, line),
        _ => {
            let cancel = CancelToken::new();
            let response = match Request::from_line(line) {
                Ok(request) => pg_service::handle(session, request, &CallCtx { cancel: &cancel }),
                Err(refused) => *refused,
            };
            (
                serde_json::to_value(response).expect("a response serializes"),
                false,
            )
        }
    }
}

/// `shutdown` and the ops not yet in `pg-service`.
fn handle_legacy(ctx: &Context, line: &str) -> (Value, bool) {
    let (id, object) = match request_envelope(line) {
        Ok(envelope) => envelope,
        Err(response) => return (response, false),
    };
    let object = &object;
    match object.get("op").and_then(Value::as_str) {
        Some("shutdown") => (json!({"id": id, "type": "bye"}), true),
        Some("generate") => (
            generate_response(ctx.grammar, ctx.morpher, id, object, None),
            false,
        ),
        Some("inventory") => (
            catch_unwind(AssertUnwindSafe(|| {
                crate::serve_inventory::handle(ctx.grammar, ctx.morpher, &id, object)
            }))
            .unwrap_or_else(|_| error_response(&id, "internal", "inventory panicked; see stderr")),
            false,
        ),
        Some("match") => (
            catch_unwind(AssertUnwindSafe(|| {
                crate::serve_match::handle(ctx.grammar, ctx.morpher, &id, object)
            }))
            .unwrap_or_else(|_| error_response(&id, "internal", "matcher panicked; see stderr")),
            false,
        ),
        Some("effects") => (
            catch_unwind(AssertUnwindSafe(|| {
                crate::serve_effects::handle(ctx.grammar, ctx.morpher, &id, object)
            }))
            .unwrap_or_else(|_| {
                error_response(&id, "internal", "effects scan panicked; see stderr")
            }),
            false,
        ),
        _ => unreachable!("handle_legacy is called only for shutdown and LEGACY_OPS"),
    }
}

/// The `interfaces.serveOps.parse` capability object.
pub(crate) fn describe_parse() -> Value {
    json!({
        // Hand-kept; describe_declares_the_parse_request_fields pins ruleTrace and traceDetails.
        "request": ["id", "op", "word", "traceDetails", "ruleTrace", "ruleCosts", "analyses", "morphSpans"],
        "defaultAnalyses": false,
        "defaultMorphSpans": false,
        "analyses": "true adds top-level analyses and unavailable members: the readings of a pangloss.parse-analysis row (docs/parse-analysis-format.md), the same values pangloss batch --analyses writes for the word, with no trace tree built. It cannot be combined with traceDetails, ruleTrace or ruleCosts",
        "morphSpans": "true, only with analyses, adds each reading's morphSpans exactly as pangloss batch --analyses --morph-spans writes it (null where no sound span exists, with a typed reason per morph)",
        "defaultTraceDetails": false,
        "defaultRuleTrace": false,
        "defaultRuleCosts": false,
        "ruleCosts": "true or a positive integer N (true is 8): the response gains a top-level ruleCosts object listing the N objects that reserved the most work steps for this word, with the unattributed remainder; it works on a word the parser stops on. It runs the parse with a stats collector, which does not change workSteps; with traceDetails false and no ruleTrace the parse stays untraced",
        "ruleTrace": "with traceDetails false, the JSON rule-trace tree is appended to result only when ruleTrace is true; it is neither built nor sent otherwise. traceDetails true ignores ruleTrace",
    })
}
