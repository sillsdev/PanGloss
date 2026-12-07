#![allow(clippy::print_stderr, clippy::disallowed_methods)]
//! `pangloss serve`: loads a project once, then answers line-delimited JSON parse requests on stdin/stdout.
//! Protocol: `docs/formats/serve-protocol.md`.

use std::io::{BufRead, Read, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use pg_grammar::model::Grammar;
use pg_parse::Morpher;
use pg_stats::WorkCap;
use serde_json::{json, Map, Value};

use crate::rich_trace;

/// The serve protocol version; bump only for an incompatible wire change.
pub(crate) const SERVE_PROTOCOL_VERSION: u32 = 4;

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
fn emit(value: &Value) -> std::io::Result<()> {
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
    let opts = morpher.project_parse_options();
    let load_ms = load_started.elapsed().as_millis() as u64;

    let mut ready = json!({"type": "ready", "schema": crate::formats::SERVE.schema, "schemaVersion": SERVE_PROTOCOL_VERSION, "loadMs": load_ms, "diagnostics": diagnostics});
    if parsed.timing {
        ready["timing"] = json!({
            "importMs": IMPORT_MS.load(Ordering::Relaxed),
            "compileMs": COMPILE_MS.load(Ordering::Relaxed),
        });
    }
    if emit(&ready).is_err() {
        return ExitCode::FAILURE;
    }

    let ctx = Context {
        grammar: &grammar,
        morpher: &morpher,
        opts: &opts,
        metadata: &metadata,
        timing: parsed.timing,
        guess: parsed.guess_arg == Some(true),
        identities: std::sync::OnceLock::new(),
    };
    let requests = spawn_reader();
    loop {
        let Ok(item) = requests.recv() else {
            return ExitCode::SUCCESS;
        };
        let (response, stop) = match item {
            Request::Line(buf) => match std::str::from_utf8(&buf) {
                Ok(line) if line.trim().is_empty() => continue,
                Ok(line) => handle_line(&ctx, line.trim()),
                Err(_) => (
                    error_response(
                        &Value::Null,
                        "malformed_json",
                        "request line is not valid UTF-8",
                    ),
                    false,
                ),
            },
            Request::TooLarge => (
                error_response(
                    &Value::Null,
                    "request_too_large",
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

enum Request {
    Line(Vec<u8>),
    TooLarge,
}

/// Reads stdin on its own thread so end of input is noticed even while a parse runs: EOF exits the whole process at once, abandoning any in-flight or queued request.
fn spawn_reader() -> std::sync::mpsc::Receiver<Request> {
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
                    Ok(0) => std::process::exit(0),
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
                            Ok(0) | Err(_) => std::process::exit(0),
                            Ok(_) => ended = buf.last() == Some(&b'\n'),
                        }
                    }
                    Request::TooLarge
                } else {
                    Request::Line(std::mem::take(&mut buf))
                };
                if tx.send(item).is_err() {
                    return;
                }
            }
        })
        .expect("spawn serve stdin reader");
    rx
}

struct Context<'a> {
    grammar: &'a Grammar,
    morpher: &'a Morpher<'a>,
    opts: &'a pg_parse::ParseOptions,
    metadata: &'a rich_trace::TraceMetadata,
    timing: bool,
    guess: bool,
    /// Built on the first `ruleCosts` request, then kept for the life of the server.
    identities: std::sync::OnceLock<pg_grammar::stats_identity::StatsIdentityCatalog>,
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

/// Returns the response line and whether the process should exit after writing it.
fn handle_line(ctx: &Context, line: &str) -> (Value, bool) {
    let (id, object) = match request_envelope(line) {
        Ok(envelope) => envelope,
        Err(response) => return (response, false),
    };
    let object = &object;
    match object.get("op").and_then(Value::as_str) {
        Some("shutdown") => (json!({"id": id, "type": "bye"}), true),
        Some("parse") => {
            let Some(word) = object.get("word").and_then(Value::as_str) else {
                return (
                    error_response(&id, "bad_request", "\"word\" must be a string"),
                    false,
                );
            };
            if word.is_empty() {
                return (
                    error_response(&id, "bad_request", "\"word\" must not be empty"),
                    false,
                );
            }
            let details = match object.get("traceDetails") {
                None => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => {
                    return (
                        error_response(&id, "bad_request", "\"traceDetails\" must be a boolean"),
                        false,
                    )
                }
            };
            let rule_trace = match object.get("ruleTrace") {
                None => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => {
                    return (
                        error_response(&id, "bad_request", "\"ruleTrace\" must be a boolean"),
                        false,
                    )
                }
            };
            let rule_costs = match object.get("ruleCosts") {
                None | Some(Value::Bool(false)) => None,
                Some(Value::Bool(true)) => Some(rich_trace::DEFAULT_RULE_COSTS),
                Some(Value::Number(n)) => match n.as_u64().filter(|n| *n >= 1) {
                    Some(n) => Some(usize::try_from(n).unwrap_or(usize::MAX)),
                    None => {
                        return (
                            error_response(
                                &id,
                                "bad_request",
                                "\"ruleCosts\" must be a boolean or a positive integer",
                            ),
                            false,
                        )
                    }
                },
                Some(_) => {
                    return (
                        error_response(
                            &id,
                            "bad_request",
                            "\"ruleCosts\" must be a boolean or a positive integer",
                        ),
                        false,
                    )
                }
            };
            let analyses = match bool_field(object, "analyses") {
                Ok(b) => b,
                Err(response) => return (response(&id), false),
            };
            let morph_spans = match bool_field(object, "morphSpans") {
                Ok(b) => b,
                Err(response) => return (response(&id), false),
            };
            if morph_spans && !analyses {
                return (
                    error_response(
                        &id,
                        "bad_request",
                        "\"morphSpans\" requires \"analyses\": true",
                    ),
                    false,
                );
            }
            if analyses && (details || rule_trace || rule_costs.is_some()) {
                return (
                    error_response(
                        &id,
                        "bad_request",
                        "\"analyses\" cannot be combined with \"traceDetails\", \"ruleTrace\" or \"ruleCosts\"",
                    ),
                    false,
                );
            }
            let readings = analyses.then_some(morph_spans);
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                parse_word(ctx, word, details, rule_trace, rule_costs, readings)
            }));
            let response = match outcome {
                Ok(Ok(served)) => {
                    let mut r = json!({
                        "id": id,
                        "type": "result",
                        "exitCode": served.exit_code,
                        "status": served.status,
                        "workSteps": served.work_steps,
                        "guessed": served.guessed,
                        "result": served.result,
                    });
                    if let Some(costs) = served.rule_costs {
                        r["ruleCosts"] = costs;
                    }
                    if let Some((analyses, unavailable)) = served.readings {
                        r["analyses"] = analyses;
                        r["unavailable"] = unavailable;
                    }
                    if ctx.timing {
                        r["timing"] =
                            json!({"parseMs": served.parse_ms, "renderMs": served.render_ms});
                    }
                    r
                }
                Ok(Err((code, message))) => error_response(&id, code, &message),
                Err(_) => error_response(&id, "internal", "parser panicked; see stderr"),
            };
            (response, false)
        }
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
        Some(other) => (
            error_response(&id, "unknown_op", &format!("unknown op: {other}")),
            false,
        ),
        None => (
            error_response(&id, "bad_request", "\"op\" must be a string"),
            false,
        ),
    }
}

/// One answered parse: the cold command's stdout and exit code, the word's search counts, and the phase timings.
struct Served {
    result: Value,
    exit_code: i32,
    status: &'static str,
    /// Whether the guesser found the analyses, whatever the `--guess` flag.
    guessed: bool,
    work_steps: usize,
    /// The `ruleCosts` object, present only when the request asked for it.
    rule_costs: Option<Value>,
    /// The `analyses` and `unavailable` members of a `batch --analyses` row, present only when the request asked for `analyses`.
    readings: Option<(Value, Value)>,
    parse_ms: u64,
    render_ms: u64,
}

/// An optional boolean request field: `false` when absent, else the value, or the `bad_request` response builder.
fn bool_field(
    object: &Map<String, Value>,
    name: &'static str,
) -> Result<bool, impl FnOnce(&Value) -> Value> {
    match object.get(name) {
        None => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(move |id: &Value| {
            error_response(id, "bad_request", &format!("\"{name}\" must be a boolean"))
        }),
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

/// The same work `pangloss parse` does after loading. `traceDetails: true` is `parse <p> <w> --trace --json --trace-details`; `false` is `parse <p> <w> --trace --json`, minus the rule-trace tree unless `rule_trace`. `result` is the cold stdout: a JSON document, or the verbatim text for `false`.
fn parse_word(
    ctx: &Context,
    word: &str,
    details: bool,
    rule_trace: bool,
    rule_costs: Option<usize>,
    readings: Option<bool>,
) -> Result<Served, (&'static str, String)> {
    let render_err = |e: String| ("render_failed", e);
    if details {
        let sink = pg_rules::trace::TreeTraceSink::with_failure_context();
        let started = Instant::now();
        let (outcome, rows) = ctx
            .morpher
            .parse_word_traced_with_stats(word, ctx.opts, &sink);
        let parse_ms = started.elapsed().as_millis() as u64;
        let rendered = rich_trace::render(
            ctx.grammar,
            &sink,
            sink.root(),
            word,
            &outcome,
            &rows,
            started.elapsed(),
            ctx.metadata,
            rule_costs,
        )
        .map_err(render_err)?;
        let render_ms = (started.elapsed().as_millis() as u64).saturating_sub(parse_ms);
        let value = serde_json::from_str(&rendered).map_err(|e| render_err(e.to_string()))?;
        // The document carries ruleCosts itself (v6), so the response does not repeat it.
        return Ok(Served {
            result: value,
            exit_code: 0,
            status: crate::outcome_status(&outcome),
            guessed: outcome.guessed,
            work_steps: outcome.work_steps,
            rule_costs: None,
            readings: None,
            parse_ms,
            render_ms,
        });
    }
    if let Some(morph_spans) = readings {
        return parse_word_readings(ctx, word, morph_spans);
    }
    let sink = pg_rules::trace::TreeTraceSink::new();
    let started = Instant::now();
    // The tree sink is the cost; without ruleTrace the parse runs on the no-op sink.
    let mut rows = Vec::new();
    let outcome = match (rule_trace, rule_costs.is_some()) {
        (true, true) => {
            let (outcome, collected) = ctx
                .morpher
                .parse_word_traced_with_stats(word, ctx.opts, &sink);
            rows = collected;
            outcome
        }
        (true, false) => ctx.morpher.parse_word_traced(word, ctx.opts, &sink),
        (false, true) => {
            let (outcome, collected) = ctx.morpher.parse_word_with_stats(word, ctx.opts);
            rows = collected;
            outcome
        }
        (false, false) => ctx.morpher.parse_word_opts(word, ctx.opts),
    };
    let rule_costs = rule_costs_for(ctx, &rows, &outcome, rule_costs).map_err(render_err)?;
    let parse_ms = started.elapsed().as_millis() as u64;
    let render_started = Instant::now();
    let mut stdout = format!("{}\t{}\n", word, outcome.signature());
    if ctx.guess {
        stdout.push_str(&format!("guessed:\t{}\n", outcome.guessed));
    }
    if let Some(root) = sink.root().filter(|_| rule_trace) {
        stdout.push_str(&crate::trace_render::render_json(ctx.grammar, &sink, root));
    }
    Ok(Served {
        result: Value::String(stdout),
        exit_code: 0,
        status: crate::outcome_status(&outcome),
        guessed: outcome.guessed,
        work_steps: outcome.work_steps,
        rule_costs,
        readings: None,
        parse_ms,
        render_ms: render_started.elapsed().as_millis() as u64,
    })
}

/// An untraced parse that also projects each reading as `batch --analyses` does, through the batch row writer's own `projected_analyses`; `morph_spans` adds the spans `batch --morph-spans` writes. `result` is the plain signature text.
fn parse_word_readings(
    ctx: &Context,
    word: &str,
    morph_spans: bool,
) -> Result<Served, (&'static str, String)> {
    let started = Instant::now();
    let opts = ctx.opts.with_morph_spans(morph_spans);
    let (outcome, reports) = ctx.morpher.parse_word_reports(word, &opts);
    let parse_ms = started.elapsed().as_millis() as u64;
    let render_started = Instant::now();
    let row_reports = crate::RowReports {
        reports: &reports,
        morph_spans,
        rules: None,
    };
    let (analyses, unavailable) = crate::projected_analyses(
        &outcome,
        ctx.grammar,
        morph_spans.then_some(&row_reports),
        false,
    );
    let render_err = |e: serde_json::Error| ("render_failed", e.to_string());
    let analyses = serde_json::to_value(analyses).map_err(render_err)?;
    let unavailable = serde_json::to_value(unavailable).map_err(render_err)?;
    let mut stdout = format!("{}\t{}\n", word, outcome.signature());
    if ctx.guess {
        stdout.push_str(&format!("guessed:\t{}\n", outcome.guessed));
    }
    Ok(Served {
        result: Value::String(stdout),
        exit_code: 0,
        status: crate::outcome_status(&outcome),
        guessed: outcome.guessed,
        work_steps: outcome.work_steps,
        rule_costs: None,
        readings: Some((analyses, unavailable)),
        parse_ms,
        render_ms: render_started.elapsed().as_millis() as u64,
    })
}

/// The `ruleCosts` object for a request that asked for one.
fn rule_costs_for(
    ctx: &Context,
    rows: &[pg_rules::stats::StatsRow],
    outcome: &pg_parse::ParseOutcome,
    top_n: Option<usize>,
) -> Result<Option<Value>, String> {
    let Some(top_n) = top_n else {
        return Ok(None);
    };
    let identities = ctx
        .identities
        .get_or_init(|| pg_grammar::stats_identity::StatsIdentityCatalog::new(ctx.grammar));
    rich_trace::rule_costs_json(ctx.grammar, identities, rows, outcome, top_n).map(Some)
}
