//! `parse <grammar> <word>`: one word, answered by the service `parse` op over a session the command opens. Only the rejection trace still reads the morpher directly (#1018).

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use pg_grammar::model::Grammar;
use pg_parse::WordAnalysis;
use pg_service::ops::parse::{Document, ParseParts, ParseRequest, RuleCosts};
use pg_service::session::{GrammarSource, LoadReport, Session};
use pg_service::translation::{TranslationAnswer, TranslationMode};
use pg_service::{rich_trace, CallCtx, CancelToken};
use pg_stats::WorkCap;

use crate::rank_readings::{self, PackInput};
use crate::{
    cli_args, diagnostic, grammar_health, load_diagnostic_grammar, load_grammar_with_wfi_glosses,
    parse_word_mem_cap, parse_work_cap, retire, validate_details, DEFAULT_WORK_CAP,
};

/// `parse <grammar> <word> [flags...]`: traces and/or glosses exactly one word's analyses. Flag semantics are detailed in the top-level usage banner; `--gloss` never touches the `word\tsignature` parity line.
pub(crate) fn run_parse(args: &[String]) -> Result<(), String> {
    let parsed = cli_args::parse("parse", args)?;
    diagnostic::with_options(&parsed, run_parse_impl)
}

fn run_parse_impl(
    parsed: &cli_args::Parsed,
    diagnostic: Option<diagnostic::Options<'_>>,
) -> Result<(), String> {
    let mut trace_dest: Option<Option<String>> = None; // None = --trace not given; Some(None) = stdout; Some(Some(path)) = file
    let mut json_trace = false;
    let mut trace_details = false;
    let mut morph_occurrences = false;
    let mut gloss = false;
    let mut translate = TranslationMode::Off;
    let mut name = false;
    let mut include_wfi_glosses = false;
    let mut guess_arg: Option<bool> = None;
    let mut refuse_listed_stem_guesses = false;
    let mut redundant_deletions_arg: Option<bool> = None;
    let mut work_cap = DEFAULT_WORK_CAP;
    let mut word_mem_cap = Some(pg_parse::morpher::DEFAULT_WORD_MEM_CAP_BYTES);
    let mut word_timeout = None;
    let mut without_arg: Option<Vec<String>> = None;
    let mut rule_costs: Option<usize> = None;

    for flag in parsed.flags() {
        match flag.name {
            "--rule-costs" => {
                rule_costs = Some(match flag.value.as_deref() {
                    None => rich_trace::DEFAULT_RULE_COSTS,
                    Some(n) => n.parse::<usize>().ok().filter(|n| *n >= 1).ok_or_else(|| {
                        crate::cli_error::usage("--rule-costs must be a positive integer")
                    })?,
                });
            }
            "--without" => {
                retire::merge_ids(
                    &mut without_arg,
                    retire::parse_ids(flag.arg(), "--without")?,
                );
            }
            "--trace" => trace_dest = Some(flag.value.clone()),
            "--json" => json_trace = true,
            "--trace-details" => trace_details = true,
            "--morph-occurrences" => morph_occurrences = true,
            "--name" => name = true,
            "--gloss" => gloss = true,
            "--translate" => {
                translate = match flag.value.as_deref() {
                    None => TranslationMode::Basic,
                    Some("explain") => TranslationMode::Explain,
                    Some("ir") => TranslationMode::Ir,
                    Some(other) => {
                        return Err(crate::cli_error::usage(format!(
                            "--translate expects explain or ir, got `{other}`"
                        )))
                    }
                };
            }
            "--include-wfi-glosses" => include_wfi_glosses = true,
            "--guess" => guess_arg = parsed.boolean("--guess"),
            "--refuse-listed-stem-guesses" => refuse_listed_stem_guesses = true,
            "--remove-redundant-deletion-unapplications" => {
                redundant_deletions_arg =
                    parsed.boolean("--remove-redundant-deletion-unapplications");
            }
            "--work-cap" => work_cap = parse_work_cap(flag.arg())?,
            "--word-mem-cap-mib" => word_mem_cap = parse_word_mem_cap(flag.arg())?,
            "--word-timeout-ms" => {
                word_timeout = Some(Duration::from_millis(flag.arg().parse::<u64>().map_err(
                    |_| crate::cli_error::usage("--word-timeout-ms must be an integer"),
                )?));
            }
            // The rejection-trace flags are read by `diagnostic::with_options`.
            _ => {}
        }
    }
    if diagnostic.is_some() && (trace_dest.is_some() || trace_details) {
        return Err(diagnostic::error(
            "unsupported",
            "legacy trace cannot be combined with rejection trace",
        ));
    }
    if without_arg.is_some() && (diagnostic.is_some() || trace_details) {
        return Err(crate::cli_error::usage(
            "--without cannot be combined with --trace-details or a rejection trace",
        ));
    }
    if rule_costs.is_some()
        && (diagnostic.is_some()
            || (trace_dest.is_some() && !trace_details)
            || without_arg.is_some())
    {
        return Err(crate::cli_error::usage(
            "--rule-costs cannot be combined with --trace without --trace-details, --without or a rejection trace"
                ));
    }
    if json_trace && trace_dest.is_none() {
        return Err(crate::cli_error::usage(
            "--json writes the trace as JSON, so it needs --trace",
        ));
    }
    validate_details(trace_dest.is_some(), json_trace, trace_details, gloss)?;
    if translate.is_enabled()
        && (trace_dest.is_some() || rule_costs.is_some() || diagnostic.is_some())
    {
        return Err(crate::cli_error::usage(
            "--translate cannot be combined with --trace, --rule-costs or a rejection trace",
        ));
    }
    if include_wfi_glosses && !translate.is_enabled() {
        return Err(crate::cli_error::usage(
            "--include-wfi-glosses requires --translate",
        ));
    }
    if morph_occurrences && !trace_details {
        return Err(crate::cli_error::usage(
            "--morph-occurrences requires --trace-details",
        ));
    }
    if refuse_listed_stem_guesses && guess_arg == Some(false) {
        return Err(crate::cli_error::usage(
            "--refuse-listed-stem-guesses requires guessing to be enabled (remove --guess=false)",
        ));
    }
    let ranking = rank_readings::Request::of(parsed);
    if let Some(ranking) = &ranking {
        ranking.refuse_with(&[
            ("--trace", trace_dest.is_some()),
            ("--rule-costs", rule_costs.is_some()),
            ("--translate", translate.is_enabled()),
            ("--without", without_arg.is_some()),
            ("a rejection trace", diagnostic.is_some()),
        ])?;
    }
    let [grammar_path, word] = parsed.positionals() else {
        unreachable!("the parser enforces parse's two positionals");
    };
    let is_pack = crate::serve::is_pgpack_path(grammar_path);
    if is_pack {
        PackInput::refuse_with(&[
            ("--trace-details", trace_details),
            ("--without", without_arg.is_some()),
            ("a rejection trace", diagnostic.is_some()),
            ("--include-wfi-glosses", include_wfi_glosses),
        ])?;
    }
    let mut pack_training = None;

    let mut diagnostic_slots = None;
    let (grammar, warnings, trace_metadata) = if is_pack {
        let (grammar, metadata, training) = PackInput::open(grammar_path)?.for_parse();
        pack_training = training;
        (grammar, Vec::new(), metadata)
    } else if let Some(options) = &diagnostic {
        options.distinct_from(std::iter::once(grammar_path.as_str()))?;
        let (loaded, slots) = load_diagnostic_grammar(grammar_path)?;
        diagnostic_slots = Some(slots);
        (
            loaded.grammar,
            loaded.warnings,
            loaded.metadata.expect("diagnostic grammar identity"),
        )
    } else if trace_details {
        let load = crate::serve::load_grammar_for_serve(grammar_path)?;
        (load.grammar, load.warnings, load.metadata)
    } else if let Some(ids) = &without_arg {
        let (grammar, warnings) =
            retire::load_without(grammar_path, ids, "--without", include_wfi_glosses)?;
        (grammar, warnings, rich_trace::TraceMetadata::default())
    } else {
        let (grammar, warnings) = load_grammar_with_wfi_glosses(grammar_path, include_wfi_glosses)?;
        (grammar, warnings, rich_trace::TraceMetadata::default())
    };
    grammar_health::echo_load_warnings(&warnings);
    if refuse_listed_stem_guesses && !guess_arg.unwrap_or(grammar.guess_roots) {
        return Err(crate::cli_error::usage(
            "--refuse-listed-stem-guesses requires guessing to be enabled (pass --guess)",
        ));
    }
    let ranker = ranking
        .as_ref()
        .map(|ranking| ranking.ranker(&grammar, pack_training.as_ref()))
        .transpose()?;
    let config = crate::engine_config(work_cap, word_mem_cap, word_timeout)
        .with_redundant_deletions(redundant_deletions_arg)
        .with_guess(guess_arg)
        .with_refuse_listed_stem_guesses(refuse_listed_stem_guesses);
    let session = open_session(Arc::clone(&grammar), trace_metadata.clone(), config);
    let guess = guess_arg == Some(true);

    let text_trace = trace_dest.is_some() && !json_trace && !trace_details;
    if let Some(options) = diagnostic {
        let morpher = session.parse_morpher();
        let opts = morpher
            .project_parse_options()
            .with_refuse_listed_stem_guesses(refuse_listed_stem_guesses);
        let identity = diagnostic::identity(
            &grammar,
            &trace_metadata,
            diagnostic_slots.as_ref().expect("diagnostic slot bindings"),
        )?;
        let mut trace = diagnostic::Run::begin(
            options,
            identity,
            diagnostic::SearchOptions {
                guess: opts.guess_root,
                final_templates: grammar.always_enforce_final_templates,
                work_cap,
                timeout_ms: word_timeout.map(|time| time.as_millis() as u64),
                memory_bytes: word_mem_cap,
                capture_bytes: None,
            },
            diagnostic::Scope {
                source: word,
                row_count: 1,
                start: 0,
            },
        )?;
        let (outcome, row) = trace.parse(&morpher, &opts, 0, word);
        trace.write_row(row)?;
        trace.finish()?;
        println!("{}\t{}", word, outcome.signature());
        print_guessed_line(guess, outcome.guessed);
        print_gloss_lines(&grammar, &outcome.structured, None, word, gloss);
        if let Some(note) = incomplete_parse_note(outcome.stop_reasons()) {
            crate::grammar_health::echo_note(&format!("pangloss parse: {note}"));
        }
        return Ok(());
    }

    if name && !translate.is_enabled() {
        return Err(crate::cli_error::usage("--name requires --translate"));
    }
    let request = ParseRequest {
        word: word.clone(),
        trace_details,
        rule_trace: trace_dest.is_some() && !trace_details,
        rule_costs: rule_costs.map_or(RuleCosts::Off, RuleCosts::Top),
        analyses: translate.is_enabled(),
        morph_spans: false,
        morph_occurrences,
        translation: translate,
        name,
        include_wfi_glosses,
        verdict: false,
        case_policy: None,
        language: None,
        grammar_id: None,
    };
    let parts = if text_trace {
        ask_text_trace(&session, request)?
    } else {
        ask(&session, request)?
    };
    match parts.document {
        Document::Details(text) => {
            let dest = trace_dest.expect("--trace-details requires --trace");
            return write_document(&dest, text);
        }
        Document::DetailsRaw(raw) => {
            let dest = trace_dest.expect("--trace-details requires --trace");
            return write_document(&dest, raw.get().to_string());
        }
        _ => {}
    }
    print!("{}", parts.head);
    if !guess && parts.guessed {
        crate::grammar_health::echo_note(GUESSED_NOTE);
    }
    if text_trace {
        println!("{}", work_line(parts.work_steps, work_cap));
    }
    if let Some(costs) = &parts.rule_costs {
        println!("ruleCosts:\t{costs}");
    }
    let ranked = ranker.as_ref().map(|ranker| ranker.rank(&parts.structured));
    if let Some(ranked) = &ranked {
        rank_readings::print_reading_lines(session.grammar(), &parts.structured, ranked, word);
    }
    let order = ranked.as_ref().map(|ranked| ranked.order.as_slice());
    print_gloss_lines(session.grammar(), &parts.structured, order, word, gloss);
    if let Some(translation) = &parts.translation {
        print_translation_lines(translation, translate)?;
    }
    match (trace_dest, parts.document) {
        (Some(dest), Document::Tree(tree)) => write_document(&dest, tree)?,
        (Some(dest), Document::None) if text_trace => write_document(&dest, String::new())?,
        _ => {}
    }
    if let Some(note) = incomplete_parse_note(parts.stops) {
        crate::grammar_health::echo_note(&format!("pangloss parse: {note}"));
    }
    Ok(())
}

/// A session over a grammar the command loaded: the command's flags are its engine configuration, so they bound the word as `serve`'s do.
fn open_session(
    grammar: Arc<Grammar>,
    metadata: rich_trace::TraceMetadata,
    config: pg_parse::EngineConfig,
) -> Session {
    let source = GrammarSource {
        semantic_hash: metadata.grammar_hash.clone().unwrap_or_default(),
        writing_system_digest: metadata.writing_system_digest.clone(),
    };
    Session::open(
        grammar,
        source,
        config,
        LoadReport {
            metadata,
            ..LoadReport::default()
        },
    )
}

/// Answers one `parse` through the service, as `serve` does, with no cancel.
fn ask(session: &Session, request: ParseRequest) -> Result<ParseParts, String> {
    let cancel = CancelToken::new();
    pg_service::handle_parse(
        session,
        "parse",
        request,
        None,
        &CallCtx {
            cancel: &cancel,
            marks: None,
        },
    )
    .map_err(|error| error.message)
}

/// Answers one `parse --trace` through the service with indented text trace output.
fn ask_text_trace(session: &Session, request: ParseRequest) -> Result<ParseParts, String> {
    let cancel = CancelToken::new();
    pg_service::handle_parse_text_trace(
        session,
        "parse",
        request,
        None,
        &CallCtx {
            cancel: &cancel,
            marks: None,
        },
    )
    .map_err(|error| error.message)
}

/// Writes a trace document to stdout, or to `dest` when `--trace` named a file.
#[allow(clippy::print_stdout)]
fn write_document(dest: &Option<String>, text: String) -> Result<(), String> {
    match dest {
        None => print!("{text}"),
        Some(path) => fs::write(path, text).map_err(|e| format!("write {path}: {e}"))?,
    }
    Ok(())
}

/// The text-trace `work:` line: the word's work steps, the same count `--work-cap` bounds and `batch --work-columns` writes.
fn work_line(work_steps: usize, work_cap: WorkCap) -> String {
    match work_cap {
        WorkCap::Finite(cap) => format!("work:\t{work_steps} of {cap}"),
        WorkCap::Unbounded => format!("work:\t{work_steps} of unbounded"),
    }
}

/// The stderr note for a parse the search stopped on: an honest non-answer, so the exit stays 0.
fn incomplete_parse_note(stops: pg_parse::StopReasons) -> Option<String> {
    let flags: Vec<_> = [
        (stops.capped, "capped"),
        (stops.timed_out, "timed_out"),
        (stops.invalid_shape, "invalid_shape"),
    ]
    .into_iter()
    .filter_map(|(present, flag)| present.then_some(flag))
    .collect();
    (!flags.is_empty()).then(|| {
        format!(
            "parse incomplete: {}; stdout is diagnostic, not a confirmed result",
            flags.join(", ")
        )
    })
}

/// Marks a guessed result so it is never indistinguishable from a confirmed one: a stdout `guessed:` line right after the parity line when `--guess` was passed, otherwise a stderr note, so stdout keeps the layout of a run without `--guess`.
fn print_guessed_line(guess_requested: bool, guessed: bool) {
    if guess_requested {
        println!("guessed:\t{guessed}");
    } else if guessed {
        crate::grammar_health::echo_note(GUESSED_NOTE);
    }
}

/// The stderr marker for analyses guessed because the project, not the command line, enabled guessing.
const GUESSED_NOTE: &str = "note: these analyses were guessed from a lexical pattern, not found in the lexicon; the project's GuessRoots setting enabled guessing, and --guess=false turns it off";

/// A `translation:` line per reading, optional `explain` provenance lines, or JSON for `ir`.
fn print_translation_lines(
    translation: &TranslationAnswer,
    mode: TranslationMode,
) -> Result<(), String> {
    if mode == TranslationMode::Ir {
        let json = serde_json::to_string(translation).map_err(|e| e.to_string())?;
        println!("translation:\t{json}");
        return Ok(());
    }
    let value = serde_json::to_value(translation).map_err(|e| e.to_string())?;
    let word = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
    if let Some(reason) = value["reason"].as_str() {
        println!("translation:\tunavailable: {reason}");
    }
    if value["status"] == "partial" {
        println!("translation:\tpartial: a limit stopped the parse");
    }
    for reading in value["readings"].as_array().into_iter().flatten() {
        let mut line = format!(
            "translation:\t{}\t{}",
            word(&reading["text"]),
            word(&reading["source"])
        );
        let doubts: Vec<String> = reading["uncertain"]
            .as_array()
            .into_iter()
            .flatten()
            .map(word)
            .collect();
        if !doubts.is_empty() {
            line.push_str(&format!("\tuncertain: {}", doubts.join(", ")));
        }
        println!("{line}");
        if mode == TranslationMode::Explain {
            if let Some(explain) = reading.get("explain") {
                for p in explain["pieces"].as_array().into_iter().flatten() {
                    let mut detail = format!("  piece {}:\t{}", p["piece"], word(&p["outcome"]));
                    if let Some(src) = p["semOpSource"].as_str() {
                        detail.push_str(&format!("\tsource={src}"));
                    }
                    if let Some(err) = p["errorReason"].as_str() {
                        detail.push_str(&format!("\terror={err}"));
                    }
                    if let Some(drop) = p["dropReason"].as_str() {
                        detail.push_str(&format!("\tdrop={drop}"));
                    }
                    if let Some(by) = p["coveredByEntry"].as_str() {
                        detail.push_str(&format!("\tby={by}"));
                    }
                    println!("{detail}");
                }
                for tie in explain["ties"].as_array().into_iter().flatten() {
                    println!(
                        "  tie {}:\t{}",
                        word(&tie["kind"]),
                        tie["items"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(word)
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                }
            }
        }
    }
    if translation.truncated {
        println!("translation:\tmore readings were cut");
    }
    Ok(())
}

/// For each analysis, prints a `gloss:` line when `--gloss` was given, in `order` when `--rank-readings` gave one; reads `.structured`, not `.analyses`, since `gloss_bundle` needs numeric morpheme ordinals.
fn print_gloss_lines(
    grammar: &Grammar,
    structured: &[WordAnalysis],
    order: Option<&[usize]>,
    word: &str,
    gloss: bool,
) {
    if !gloss {
        return;
    }
    let listed: Vec<usize> =
        order.map_or_else(|| (0..structured.len()).collect(), <[usize]>::to_vec);
    for index in listed {
        let bundle = pg_realize::gloss_bundle(grammar, &structured[index]);
        println!("gloss:\t{}", pg_realize::leipzig(&bundle, word));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The flags that bound a word are the session's ceilings, the same `limits` `serve` announces in `ready`.
    #[test]
    fn bound_flags_become_the_sessions_envelope_ceilings() {
        let grammar =
            Arc::new(pg_grammar::load(crate::tests::MINI_GRAMMAR_XML).expect("mini grammar loads"));
        let config = crate::engine_config(
            WorkCap::Finite(std::num::NonZeroU64::new(7).unwrap()),
            Some(3 * 1024 * 1024),
            Some(Duration::from_millis(250)),
        );
        let session = open_session(grammar, rich_trace::TraceMetadata::default(), config);
        let limits = session.ceilings();
        assert_eq!(limits.work_steps, Some(7));
        assert_eq!(limits.time_ms, Some(250));
        assert_eq!(limits.mem_mib, Some(3));
        let parts =
            ask(&session, request("kat", RequestMode::Plain)).expect("a stopped word is an answer");
        assert_eq!(parts.status.as_str(), "CAP");
        assert!(parts.stops.capped);
    }

    #[derive(Clone, Copy)]
    enum RequestMode {
        Plain,
        Tree,
        Details,
        Costs,
        Readings,
    }

    fn request(word: &str, mode: RequestMode) -> ParseRequest {
        ParseRequest {
            word: word.to_string(),
            trace_details: matches!(mode, RequestMode::Details),
            rule_trace: matches!(mode, RequestMode::Tree),
            rule_costs: if matches!(mode, RequestMode::Costs) {
                RuleCosts::Top(3)
            } else {
                RuleCosts::Off
            },
            analyses: matches!(mode, RequestMode::Readings),
            morph_spans: false,
            morph_occurrences: false,
            translation: TranslationMode::Off,
            name: false,
            include_wfi_glosses: false,
            verdict: false,
            case_policy: None,
            language: None,
            grammar_id: None,
        }
    }

    /// Timing fields differ between two runs of one word.
    fn without_timings(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, member) in map.iter_mut() {
                    if key.ends_with("Ns") {
                        *member = serde_json::Value::Null;
                    } else {
                        without_timings(member);
                    }
                }
            }
            serde_json::Value::Array(items) => items.iter_mut().for_each(without_timings),
            _ => {}
        }
    }

    /// What the command prints (`head` then `document`) is the `result` serve answers for the same request, in every mode.
    #[test]
    fn command_bytes_equal_the_result_serve_answers() {
        let grammar =
            Arc::new(pg_grammar::load(crate::tests::MINI_GRAMMAR_XML).expect("mini grammar loads"));
        let config = crate::engine_config(WorkCap::Unbounded, None, None);
        let session = open_session(grammar, rich_trace::TraceMetadata::default(), config);
        let cancel = CancelToken::new();
        for mode in [
            RequestMode::Plain,
            RequestMode::Tree,
            RequestMode::Details,
            RequestMode::Costs,
            RequestMode::Readings,
        ] {
            let served = pg_service::handle(
                &session,
                pg_service::Request {
                    id: "serve".to_string(),
                    schema_version: None,
                    max_work: None,
                    word_timeout_ms: None,
                    max_mem_mib: None,
                    op: pg_service::Op::Parse(request("kat", mode)),
                },
                &CallCtx {
                    cancel: &cancel,
                    marks: None,
                },
            );
            let pg_service::Response::Result(pg_service::Answer {
                body:
                    pg_service::AnswerBody::Parse(pg_service::ops::parse::ParseReply::Parse(served)),
                ..
            }) = served
            else {
                panic!("serve answers a parse with a result");
            };
            let parts = ask(&session, request("kat", mode)).expect("parses");
            let mut printed = match &parts.document {
                Document::Details(text) => serde_json::from_str(text).unwrap(),
                Document::DetailsRaw(raw) => serde_json::from_str(raw.get()).unwrap(),
                Document::Tree(tree) => serde_json::Value::String(format!("{}{tree}", parts.head)),
                Document::None => serde_json::Value::String(parts.head.clone()),
            };
            let mut result = served.result.to_value();
            without_timings(&mut printed);
            without_timings(&mut result);
            assert_eq!(printed, result);
        }
    }

    #[test]
    fn text_trace_through_service_matches_direct_render_text() {
        let grammar =
            Arc::new(pg_grammar::load(crate::tests::MINI_GRAMMAR_XML).expect("mini grammar loads"));
        let config = crate::engine_config(WorkCap::Unbounded, None, None);
        let session = open_session(grammar, rich_trace::TraceMetadata::default(), config);

        let morpher = session.parse_morpher();
        let opts = morpher.project_parse_options();
        let sink = pg_rules::trace::TreeTraceSink::new();
        let (outcome, _) =
            morpher.parse_word_run("kat", &opts, &pg_parse::ParseRun::default().trace(&sink));
        let expected_tree = match sink.root() {
            Some(root) => pg_service::trace_render::render_text(session.grammar(), &sink, root),
            None => String::new(),
        };

        let parts = ask_text_trace(&session, request("kat", RequestMode::Tree)).expect("parses");
        let actual_tree = match parts.document {
            Document::Tree(tree) => tree,
            Document::None => String::new(),
            Document::Details(_) | Document::DetailsRaw(_) => {
                panic!("text trace must not return Details")
            }
        };
        assert_eq!(parts.head, format!("kat\t{}\n", outcome.signature()));
        assert_eq!(parts.work_steps, outcome.work_steps);
        assert_eq!(parts.stops, outcome.stop_reasons());
        assert_eq!(actual_tree, expected_tree);
    }
}
