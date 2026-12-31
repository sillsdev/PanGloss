#![allow(clippy::print_stderr, clippy::disallowed_methods)]
//! `pangloss serve`: the adapter for `pg-service`; protocol in `docs/formats/serve-protocol.md`.

use std::io::{BufRead, Read, Write};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pg_service::{
    Bye, CallCtx, CancelToken, DocumentStatsLimits, EngineTarget, ErrorBody, ErrorCode,
    GrammarInput, GrammarSource, LoadReport, LoadTiming, Request, ResourceProfile, Response,
    Session,
};
use pg_stats::WorkCap;
use serde_json::{json, Value};

pub(crate) mod spelling_marks;

/// Wall-clock milliseconds of the snapshot read (json) or fwdata import, recorded by the grammar loader for `--timing`.
pub(crate) static IMPORT_MS: AtomicU64 = AtomicU64::new(0);
/// Wall-clock milliseconds of grammar compilation, recorded by the grammar loader for `--timing`.
pub(crate) static COMPILE_MS: AtomicU64 = AtomicU64::new(0);

/// Stores `elapsed`, in milliseconds, into `slot`.
pub(crate) fn record_ms(slot: &AtomicU64, elapsed: Duration) {
    slot.store(elapsed.as_millis() as u64, Ordering::Relaxed);
}

pub(crate) struct ServeArgs {
    project: Option<String>,
    /// `(optional language override, path)` of each `--grammar`, in order given.
    grammars: Vec<(Option<String>, String)>,
    resource_profile: ResourceProfile,
    work_cap: WorkCap,
    word_mem_cap: Option<usize>,
    redundant_deletions_arg: Option<bool>,
    word_timeout: Option<Duration>,
    guess_arg: Option<bool>,
    refuse_listed_stem_guesses: bool,
    include_wfi_glosses: bool,
    timing: bool,
    /// `(language, prefix)` of each `--dictionary`, in order given.
    dictionaries: Vec<(String, String)>,
    /// `(language, path)` of each `--spelling-marks`, in order given.
    spelling_marks: Vec<(String, String)>,
    /// Optional `pangloss-text-policy/v1` TOML path for Layer 3 workspace override.
    text_policy: Option<String>,
    doc_stats_limits: DocumentStatsLimits,
}

/// Parses `--grammar [<language>=]<path>`. A path containing `=` before any separator is only treated as a language tag when the left side has no `/` or `\\`.
pub(crate) fn parse_grammar_arg(value: &str) -> Result<(Option<String>, String), String> {
    if let Some((lang, path)) = value.split_once('=') {
        if !lang.contains(['/', '\\']) {
            if lang.trim().is_empty() || lang.chars().any(char::is_whitespace) {
                return Err(crate::cli_error::usage(
                    "--grammar <language>=<path> needs a non-empty language tag without spaces",
                ));
            }
            if path.is_empty() {
                return Err(crate::cli_error::usage(
                    "--grammar <language>=<path> needs a non-empty path",
                ));
            }
            return Ok((Some(lang.to_string()), path.to_string()));
        }
    }
    if value.is_empty() {
        return Err(crate::cli_error::usage(
            "--grammar <path> needs a non-empty path",
        ));
    }
    Ok((None, value.to_string()))
}

pub(crate) fn parse_args(args: &[String]) -> Result<ServeArgs, String> {
    let cli = crate::cli_args::parse("serve", args)?;
    let mut project = None;
    let mut grammars = Vec::new();
    let mut resource_profile = ResourceProfile::default();
    let mut work_cap_override = None;
    let mut word_mem_cap_override = None;
    let mut word_timeout = None;
    let mut guess_arg = None;
    let mut refuse_listed_stem_guesses = false;
    let mut redundant_deletions_arg = None;
    let mut include_wfi_glosses = false;
    let mut timing = false;
    let mut dictionaries = Vec::new();
    let mut spelling_marks = Vec::new();
    let mut text_policy = None;
    let mut doc_stats_max_bytes_override = None;
    let mut doc_stats_max_docs_override = None;
    for flag in cli.flags() {
        let value = flag.value.as_deref().unwrap_or_default();
        match flag.name {
            "--project" => project = Some(value.to_string()),
            "--grammar" => grammars.push(parse_grammar_arg(value)?),
            "--resource-profile" => {
                resource_profile = value
                    .parse::<ResourceProfile>()
                    .map_err(crate::cli_error::usage)?;
            }
            "--guess" => guess_arg = cli.boolean("--guess"),
            "--refuse-listed-stem-guesses" => refuse_listed_stem_guesses = true,
            "--remove-redundant-deletion-unapplications" => {
                redundant_deletions_arg = cli.boolean("--remove-redundant-deletion-unapplications");
            }
            "--timing" => timing = true,
            "--include-wfi-glosses" => include_wfi_glosses = true,
            "--dictionary" => {
                dictionaries.push(crate::analyze_text_cmd::parse_dictionary_arg(value)?)
            }
            "--spelling-marks" => {
                spelling_marks.push(crate::serve::spelling_marks::parse_marks_arg(value)?)
            }
            "--text-policy" => text_policy = Some(value.to_string()),
            "--work-cap" => work_cap_override = Some(crate::parse_work_cap(value)?),
            "--word-mem-cap-mib" => word_mem_cap_override = Some(crate::parse_word_mem_cap(value)?),
            "--word-timeout-ms" => {
                word_timeout = Some(Duration::from_millis(value.parse::<u64>().map_err(
                    |_| crate::cli_error::usage("--word-timeout-ms must be an integer"),
                )?));
            }
            "--document-stats-max-bytes" => {
                doc_stats_max_bytes_override = Some(value.parse::<usize>().map_err(|_| {
                    crate::cli_error::usage(
                        "--document-stats-max-bytes must be a non-negative integer",
                    )
                })?);
            }
            "--document-stats-max-docs" => {
                doc_stats_max_docs_override = Some(value.parse::<usize>().map_err(|_| {
                    crate::cli_error::usage(
                        "--document-stats-max-docs must be a non-negative integer",
                    )
                })?);
            }
            other => unreachable!("serve declares no flag {other}"),
        }
    }
    let base_engine = resource_profile.engine_config(EngineTarget::Cli);
    let work_cap = work_cap_override.unwrap_or(crate::DEFAULT_WORK_CAP);
    let word_mem_cap = word_mem_cap_override.unwrap_or(base_engine.word_mem_cap);
    let mut doc_stats_limits = resource_profile.document_stats_limits();
    if let Some(max_bytes) = doc_stats_max_bytes_override {
        doc_stats_limits.max_bytes = max_bytes;
    }
    if let Some(max_docs) = doc_stats_max_docs_override {
        doc_stats_limits.max_docs = max_docs;
    }
    if project.is_none() && grammars.is_empty() {
        return Err(crate::cli_args::usage(
            "--project <path> or --grammar <path> is required",
        ));
    }
    if refuse_listed_stem_guesses && guess_arg == Some(false) {
        return Err(crate::cli_args::usage(
            "--refuse-listed-stem-guesses requires guessing to be enabled (remove --guess=false)",
        ));
    }
    Ok(ServeArgs {
        project,
        grammars,
        resource_profile,
        work_cap,
        word_mem_cap,
        redundant_deletions_arg,
        word_timeout,
        guess_arg,
        refuse_listed_stem_guesses,
        include_wfi_glosses,
        timing,
        dictionaries,
        spelling_marks,
        text_policy,
        doc_stats_limits,
    })
}

/// What `serve` takes from a project load: the grammar, its load warnings, the trace metadata and the spelling marks a FieldWorks project holds, as the document the loader reads (`None` for a snapshot, grammar XML, or a project with no marks).
pub(crate) struct ServeLoad {
    pub grammar: Arc<pg_grammar::model::Grammar>,
    pub warnings: Vec<pg_snapshot::Warning>,
    pub metadata: pg_service::rich_trace::TraceMetadata,
    pub marks: Option<pg_service::MarksDocument>,
}

pub(crate) fn load_grammar_for_serve(path: &str) -> Result<ServeLoad, String> {
    load_grammar_for_serve_with_wfi_glosses(path, false)
}

pub(crate) fn load_grammar_for_serve_with_wfi_glosses(
    path: &str,
    include_wfi_glosses: bool,
) -> Result<ServeLoad, String> {
    let loaded = crate::load_grammar_impl_with_wfi_glosses(
        path,
        true,
        crate::StatsIdentityRequest::None,
        include_wfi_glosses,
    )
    .map_err(|error| error.into_command_error())?;
    let metadata = loaded
        .metadata
        .ok_or_else(|| "rich trace metadata was not captured".to_string())?;
    crate::grammar_health::echo_substrate_report(&loaded.substrate);
    let marks = crate::serve::spelling_marks::document_of_project(
        &loaded.wordform_spellings,
        metadata
            .vernacular_writing_systems
            .first()
            .map(String::as_str),
    );
    Ok(ServeLoad {
        grammar: loaded.grammar,
        warnings: loaded.warnings,
        metadata,
        marks,
    })
}

enum ServeLoadOutcome {
    Loaded(Box<ServeLoad>),
    DictionaryClash(ErrorBody),
    LoadError(String),
}

/// Loads a grammar for `serve`, refusing a dictionary language clash after reading a snapshot's writing systems and before compiling.
fn load_grammar_for_serve_checked(
    path: &str,
    include_wfi_glosses: bool,
    dictionary_packs: Option<&[pg_service::DictionaryPack]>,
) -> ServeLoadOutcome {
    let kind = pg_load::SourceKind::sniff(std::path::Path::new(path));
    if let Some(dicts) = dictionary_packs.filter(|d| !d.is_empty()) {
        if kind != pg_load::SourceKind::HcXml {
            let import_started = Instant::now();
            let read_options = pg_load::LoadOptions {
                import: pg_load::ImportDetail::Lean,
                include_wfi_glosses,
                include_stored_analyses: false,
                ..Default::default()
            };
            let mut read = match pg_load::read_snapshot_with_options(
                std::path::Path::new(path),
                &read_options,
            ) {
                Ok(read) => read,
                Err(e) => return ServeLoadOutcome::LoadError(e.to_string()),
            };
            record_ms(&IMPORT_MS, import_started.elapsed());
            if let Err(refused) = pg_service::check_dictionary_clash(
                dicts,
                &read.snapshot.project.vernacular_writing_systems,
            ) {
                return ServeLoadOutcome::DictionaryClash(refused);
            }
            if include_wfi_glosses
                && read.snapshot.wfi_glosses.is_empty()
                && !read.wfi_glosses.is_empty()
            {
                read.snapshot.wfi_glosses = read.wfi_glosses;
            }
            let compile_started = Instant::now();
            let options = pg_load::LoadOptions {
                detail: pg_grammar::compile::CompileDetail::GrammarOnly,
                import: pg_load::ImportDetail::Lean,
                include_wfi_glosses,
                ..Default::default()
            };
            let loaded = match pg_load::compile_snapshot(&read.snapshot, read.warnings, &options) {
                Ok(loaded) => loaded,
                Err(pg_load::LoadRefusal::Compile { error, .. }) => {
                    return ServeLoadOutcome::LoadError(
                        crate::map_compile_refusal(path, error, Some(&read.snapshot))
                            .into_command_error(),
                    );
                }
                Err(other) => return ServeLoadOutcome::LoadError(other.to_string()),
            };
            record_ms(&COMPILE_MS, compile_started.elapsed());
            crate::diagnostics_out::record_load(&loaded.diagnostics);
            crate::grammar_health::echo_substrate_report(&loaded.substrate);
            let source_kind = if kind == pg_load::SourceKind::SnapshotJson {
                "snapshot"
            } else {
                "fwdata"
            };
            let metadata =
                pg_service::rich_trace::metadata_from_snapshot(read.snapshot, source_kind);
            let marks = crate::serve::spelling_marks::document_of_project(
                &read.wordform_spellings,
                metadata
                    .vernacular_writing_systems
                    .first()
                    .map(String::as_str),
            );
            return ServeLoadOutcome::Loaded(Box::new(ServeLoad {
                grammar: loaded.grammar,
                warnings: loaded.diagnostics,
                metadata,
                marks,
            }));
        }
    }
    match load_grammar_for_serve_with_wfi_glosses(path, include_wfi_glosses) {
        Ok(loaded) => ServeLoadOutcome::Loaded(Box::new(loaded)),
        Err(e) => ServeLoadOutcome::LoadError(e),
    }
}

/// Writes one protocol line and flushes; an `Err` means the host closed stdout.
fn emit<T: serde::Serialize>(value: &T) -> std::io::Result<()> {
    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::with_capacity(64 * 1024, stdout.lock());
    serde_json::to_writer(&mut out, value)?;
    out.write_all(b"\n")?;
    out.flush()
}

/// Writes one `Response` directly to stdout with raw JSON streaming and a 64 KiB buffer.
fn emit_response(response: &Response) -> std::io::Result<()> {
    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::with_capacity(64 * 1024, stdout.lock());
    response.write_json(&mut out)?;
    out.write_all(b"\n")?;
    out.flush()
}

fn fatal(code: &str, message: &str) -> ExitCode {
    let _ = emit(&json!({"type": "fatal", "code": code, "message": message}));
    ExitCode::from(crate::cli_error::CliError::new(code, message).exit_status())
}

pub(crate) fn is_pgpack_path(path: &str) -> bool {
    if std::path::Path::new(path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pgpack"))
    {
        return true;
    }
    let Ok(stat) = std::fs::metadata(path) else {
        return false;
    };
    if !stat.is_file() {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 8];
    file.read_exact(&mut magic).is_ok() && magic == pg_pack::MAGIC
}

pub(crate) fn read_bounded_pack_file(path: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
    let stat = std::fs::metadata(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    if !stat.is_file() {
        return Err(format!("cannot read {path}: it is not a regular file"));
    }
    if stat.len() > max_bytes {
        return Err(format!(
            "cannot read {path}: file size {} exceeds limit of {max_bytes} byte(s)",
            stat.len()
        ));
    }
    let file = std::fs::File::open(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let mut bytes = Vec::with_capacity(usize::try_from(stat.len()).unwrap_or(0));
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read {path}: {e}"))?;
    if bytes.len() as u64 > max_bytes {
        return Err(format!(
            "cannot read {path}: file exceeds limit of {max_bytes} byte(s)"
        ));
    }
    Ok(bytes)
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
    let dictionary_packs = match load_dictionaries(&parsed.dictionaries) {
        Ok(packs) => packs,
        Err(refused) => {
            eprintln!("pangloss serve: {}", refused.message);
            return fatal_refusal(&refused);
        }
    };
    let mut specs: Vec<(Option<String>, String)> = Vec::new();
    if let Some(project) = parsed.project {
        specs.push((None, project));
    }
    specs.extend(parsed.grammars);
    let config = parsed
        .resource_profile
        .engine_config(EngineTarget::Cli)
        .with_work_cap(parsed.work_cap.as_morpher_cap())
        .with_word_mem_cap(parsed.word_mem_cap)
        .with_word_timeout(parsed.word_timeout)
        .with_redundant_deletions(parsed.redundant_deletions_arg)
        .with_guess(parsed.guess_arg)
        .with_refuse_listed_stem_guesses(parsed.refuse_listed_stem_guesses);
    let engine = pg_service::Engine::current();
    let mut inputs: Vec<GrammarInput> = Vec::with_capacity(specs.len());
    let mut failed_grammars: Vec<pg_service::FailedGrammarEntry> = Vec::new();
    let mut pack_bundles: Vec<(usize, pg_service::LoadedPackBundle)> = Vec::new();
    let mut project_marks: Vec<pg_service::MarksDocument> = Vec::new();
    let mut project_paths: Vec<(usize, std::path::PathBuf)> = Vec::new();
    for (language_override, path) in specs {
        if let (false, Some(lang)) = (dictionary_packs.is_empty(), language_override.as_deref()) {
            if let Err(refused) =
                pg_service::check_dictionary_clash(&dictionary_packs, &[lang.to_string()])
            {
                eprintln!("pangloss serve: {}", refused.message);
                return fatal_refusal(&refused);
            }
        }
        let load_started = Instant::now();
        IMPORT_MS.store(0, Ordering::Relaxed);
        COMPILE_MS.store(0, Ordering::Relaxed);
        if is_pgpack_path(&path) {
            let loaded_pack = (|| {
                let limits = pg_pack::PackLimits::untrusted_native();
                let bytes = read_bounded_pack_file(&path, limits.version.max_total_bytes)?;
                let read = pg_pack::read_pack_with_limits(&bytes, limits)
                    .map_err(|e| format!("invalid pack {path}: {e}"))?;
                pg_service::decode_pack_bundle(&read, &limits)
                    .map_err(|e| format!("invalid pack payload {path}: {e}"))
            })();
            let bundle = match loaded_pack {
                Ok(b) => b,
                Err(msg) => {
                    eprintln!("pangloss serve: {msg}");
                    failed_grammars.push(pg_service::FailedGrammarEntry {
                        path,
                        grammar_id: None,
                        languages: language_override.into_iter().collect(),
                        code: crate::cli_error::GRAMMAR_LOAD_FAILED.to_string(),
                        message: msg,
                    });
                    continue;
                }
            };
            if !dictionary_packs.is_empty() && language_override.is_none() {
                if let Err(refused) = pg_service::check_dictionary_clash(
                    &dictionary_packs,
                    &bundle.trace_metadata.vernacular_writing_systems,
                ) {
                    eprintln!("pangloss serve: {}", refused.message);
                    return fatal_refusal(&refused);
                }
            }
            let grammar_id = pg_service::GrammarIdParts::new(&bundle.source, &engine).id();
            if let Err(msg) = pg_service::check_grammar_loadable(&bundle.grammar, &grammar_id) {
                eprintln!("pangloss serve: {msg}");
                failed_grammars.push(pg_service::FailedGrammarEntry {
                    path,
                    grammar_id: Some(grammar_id),
                    languages: pg_service::compute_bound_languages(
                        &bundle.trace_metadata,
                        language_override.as_deref(),
                    ),
                    code: crate::cli_error::GRAMMAR_LOAD_FAILED.to_string(),
                    message: msg,
                });
                continue;
            }
            let slot_idx = inputs.len();
            inputs.push(GrammarInput {
                grammar: Arc::clone(&bundle.grammar),
                source: bundle.source.clone(),
                config,
                report: LoadReport {
                    load_ms: load_started.elapsed().as_millis() as u64,
                    diagnostics: bundle.load_diagnostics(),
                    timing: parsed.timing.then_some(LoadTiming {
                        import_ms: 0,
                        compile_ms: 0,
                    }),
                    metadata: bundle.trace_metadata.clone(),
                },
                language_override,
            });
            pack_bundles.push((slot_idx, bundle));
            continue;
        }
        let ServeLoad {
            grammar,
            warnings,
            metadata,
            marks: derived_marks,
        } = match load_grammar_for_serve_checked(
            &path,
            parsed.include_wfi_glosses,
            language_override
                .is_none()
                .then_some(dictionary_packs.as_slice()),
        ) {
            ServeLoadOutcome::Loaded(loaded) => *loaded,
            ServeLoadOutcome::DictionaryClash(refused) => {
                eprintln!("pangloss serve: {}", refused.message);
                return fatal_refusal(&refused);
            }
            ServeLoadOutcome::LoadError(e) => {
                let error = crate::cli_error::CliError::from_text(&e);
                eprintln!("{}", error.stderr_text("serve"));
                failed_grammars.push(pg_service::FailedGrammarEntry {
                    path,
                    grammar_id: None,
                    languages: language_override.into_iter().collect(),
                    code: crate::cli_error::GRAMMAR_LOAD_FAILED.to_string(),
                    message: error.message,
                });
                continue;
            }
        };
        let source = GrammarSource {
            semantic_hash: metadata
                .grammar_hash
                .clone()
                .expect("serve captures the grammar hash with the trace metadata"),
            writing_system_digest: metadata.writing_system_digest.clone(),
        };
        let grammar_id = pg_service::GrammarIdParts::new(&source, &engine).id();
        if let Err(msg) = pg_service::check_grammar_loadable(&grammar, &grammar_id) {
            eprintln!("pangloss serve: {msg}");
            failed_grammars.push(pg_service::FailedGrammarEntry {
                path,
                grammar_id: Some(grammar_id),
                languages: pg_service::compute_bound_languages(
                    &metadata,
                    language_override.as_deref(),
                ),
                code: crate::cli_error::GRAMMAR_LOAD_FAILED.to_string(),
                message: msg,
            });
            continue;
        }
        crate::grammar_health::echo_load_warnings(&warnings);
        let diagnostics = crate::grammar_health::load_diagnostics(&warnings);
        if let Some(mut marks) = derived_marks {
            if let Some(lang) = &language_override {
                marks.language = lang.clone();
            }
            project_marks.push(marks);
        }
        let slot_idx = inputs.len();
        if pg_load::SourceKind::sniff(std::path::Path::new(&path)).is_fieldworks() {
            project_paths.push((slot_idx, std::path::PathBuf::from(&path)));
        }
        inputs.push(GrammarInput {
            grammar,
            source,
            config,
            report: LoadReport {
                load_ms: load_started.elapsed().as_millis() as u64,
                diagnostics: serde_json::to_value(&diagnostics).expect("diagnostics serialize"),
                timing: parsed.timing.then(|| LoadTiming {
                    import_ms: IMPORT_MS.load(Ordering::Relaxed),
                    compile_ms: COMPILE_MS.load(Ordering::Relaxed),
                }),
                metadata,
            },
            language_override,
        });
    }
    if inputs.is_empty() {
        let message = match failed_grammars.as_slice() {
            [only] => only.message.clone(),
            many => many
                .iter()
                .map(|entry| format!("{}: {}", entry.path, entry.message))
                .collect::<Vec<_>>()
                .join("; "),
        };
        return fatal(crate::cli_error::GRAMMAR_LOAD_FAILED, &message);
    }
    // Refuse --refuse-listed-stem-guesses when any loaded grammar runs with guessing off.
    if parsed.refuse_listed_stem_guesses
        && inputs
            .iter()
            .any(|input| !input.config.guess.unwrap_or(input.grammar.guess_roots))
    {
        let msg = "--refuse-listed-stem-guesses requires guessing to be enabled (pass --guess)";
        let error = crate::cli_error::CliError::new(crate::cli_error::USAGE, msg);
        eprintln!("{}", error.stderr_text("serve"));
        return fatal(&error.code, &error.message);
    }
    // Refuse conflicting embedded text policies only when no --text-policy override is passed.
    if parsed.text_policy.is_none() {
        if let Err(refused) =
            pg_service::refuse_conflicting_text_policies(pack_bundles.iter().map(|(_, b)| b))
        {
            eprintln!("pangloss serve: {}", refused.message);
            return fatal_refusal(&refused);
        }
    }
    let session = match Session::open_multi(inputs) {
        Ok(session) => session
            .with_cache_profile(parsed.resource_profile)
            .with_document_stats_limits(parsed.doc_stats_limits),
        Err(refused) => {
            eprintln!("pangloss serve: {}", refused.message);
            return fatal_refusal(&refused);
        }
    };
    let mut session = session.with_build_limits(parsed.resource_profile.build_limits());
    for (slot_idx, project_path) in project_paths {
        session = session.with_project_path(slot_idx, project_path);
    }
    for (slot_idx, bundle) in &pack_bundles {
        session = match pg_service::attach_pack_bundle_to_session(session, *slot_idx, bundle) {
            Ok(s) => s,
            Err(e) => {
                let msg = format!("cannot apply pack extras: {e}");
                eprintln!("pangloss serve: {msg}");
                return fatal(crate::cli_error::GRAMMAR_LOAD_FAILED, &msg);
            }
        };
    }
    let session = match session.with_dictionaries(dictionary_packs) {
        Ok(session) => session,
        Err(refused) => {
            eprintln!("pangloss serve: {}", refused.message);
            return fatal_refusal(&refused);
        }
    };
    let session = match hold_text_policy(session, parsed.text_policy.as_deref()) {
        Ok(session) => Arc::new(session),
        Err(refused) => {
            eprintln!("pangloss serve: {}", refused.message);
            return fatal_refusal(&refused);
        }
    };
    if let Err(message) = session.check_loadable() {
        eprintln!("pangloss serve: {message}");
        return fatal(crate::cli_error::GRAMMAR_LOAD_FAILED, &message);
    }
    let marks = match hold_spelling_marks(&session, project_marks, &parsed.spelling_marks) {
        Ok(marks) => marks,
        Err(refused) => {
            eprintln!("pangloss serve: {}", refused.message);
            return fatal_refusal(&refused);
        }
    };
    if emit(
        &session
            .ready()
            .with_spelling_marks(&marks)
            .with_failed_grammars(failed_grammars),
    )
    .is_err()
    {
        return ExitCode::FAILURE;
    }

    // Warm the screen in the background so the first `screen` or `suggest` finds it built or building (#1179, #1327).
    session.prebuild_screen();

    let requests = spawn_reader(Arc::clone(&session));
    loop {
        let Ok(item) = requests.recv() else {
            return ExitCode::SUCCESS;
        };
        let (response, stop) = match item {
            Framed::Line(buf) => match std::str::from_utf8(&buf) {
                Ok(line) if line.trim().is_empty() => continue,
                Ok(line) => handle_line(&session, &marks, line.trim()),
                Err(_) => (
                    Response::Error(ErrorBody::new(
                        ErrorCode::MalformedJson,
                        "request line is not valid UTF-8",
                    )),
                    false,
                ),
            },
            Framed::TooLarge => (
                Response::Error(ErrorBody::new(
                    ErrorCode::RequestTooLarge,
                    format!("request line exceeds {MAX_REQUEST_BYTES} bytes"),
                )),
                false,
            ),
        };
        if emit_response(&response).is_err() {
            return ExitCode::FAILURE;
        }
        if stop {
            return ExitCode::SUCCESS;
        }
    }
}

/// Binds the marks a FieldWorks project holds and each `--spelling-marks` document to the session's spelling sources. The project's marks are derived, not asked for: marks no source holds, or that a `--spelling-marks` document for the same language replaces, are dropped with a stderr warning and `serve` still starts. An explicit document for a language no source holds, or two for one language, is a refusal naming it.
fn hold_spelling_marks(
    session: &Session,
    project: Vec<pg_service::MarksDocument>,
    files: &[(String, String)],
) -> Result<pg_service::SpellingMarks, ErrorBody> {
    let mut documents: Vec<pg_service::MarksDocument> = Vec::new();
    for (language, path) in files {
        documents.push(
            crate::serve::spelling_marks::read_marks_file(language, path).map_err(|message| {
                ErrorBody::new(ErrorCode::BadRequest, message)
                    .with_field("language", language.as_str())
            })?,
        );
    }
    for derived in project {
        let replaced = documents
            .iter()
            .any(|d| d.language.eq_ignore_ascii_case(&derived.language));
        let language = derived.language.clone();
        if replaced {
            eprintln!(
                "pangloss serve: the project's spelling marks for {language:?} are replaced by the --spelling-marks document for it"
            );
        } else if let Err(refused) = pg_service::SpellingMarks::bind(session, vec![derived.clone()])
        {
            eprintln!(
                "pangloss serve: the project's spelling marks are not used: {}",
                refused.message
            );
        } else {
            documents.insert(0, derived);
        }
    }
    pg_service::SpellingMarks::bind(session, documents)
}

/// Validates `--dictionary` tags, rejects case-insensitive duplicates, and loads every pack before any grammar is opened.
fn load_dictionaries(
    dictionaries: &[(String, String)],
) -> Result<Vec<pg_service::DictionaryPack>, ErrorBody> {
    if dictionaries.is_empty() {
        return Ok(Vec::new());
    }
    for (i, (language, _)) in dictionaries.iter().enumerate() {
        if language.trim().is_empty() || language.chars().any(char::is_whitespace) {
            return Err(ErrorBody::new(
                ErrorCode::BadRequest,
                format!("--dictionary language tag must not be empty or contain whitespace (got {language:?})"),
            )
            .with_field("language", language.as_str()));
        }
        if dictionaries[..i]
            .iter()
            .any(|(prev, _)| prev.eq_ignore_ascii_case(language))
        {
            return Err(ErrorBody::new(
                ErrorCode::BadRequest,
                format!(
                    "language {language:?} already has a spelling source (another dictionary); a language has one source, a grammar or a dictionary, never both"
                ),
            )
            .with_field("language", language.as_str()));
        }
    }
    dictionaries
        .iter()
        .map(|(language, prefix)| {
            crate::analyze_text_cmd::load_dictionary(language, prefix).map_err(|message| {
                ErrorBody::new(ErrorCode::BadRequest, message)
                    .with_field("language", language.as_str())
            })
        })
        .collect()
}

fn hold_text_policy(session: Session, path: Option<&str>) -> Result<Session, ErrorBody> {
    let Some(path) = path else {
        return Ok(session);
    };
    let max_bytes = pg_service::MAX_TEXT_POLICY_BYTES as u64;
    let stat = std::fs::metadata(path).map_err(|e| {
        ErrorBody::new(
            ErrorCode::BadRequest,
            format!("cannot read text policy file {path}: {e}"),
        )
    })?;
    if !stat.is_file() {
        return Err(ErrorBody::new(
            ErrorCode::BadRequest,
            format!("cannot read text policy file {path}: it is not a regular file"),
        ));
    }
    let file = std::fs::File::open(path).map_err(|e| {
        ErrorBody::new(
            ErrorCode::BadRequest,
            format!("cannot read text policy file {path}: {e}"),
        )
    })?;
    let mut bytes = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| {
            ErrorBody::new(
                ErrorCode::BadRequest,
                format!("cannot read text policy file {path}: {e}"),
            )
        })?;
    if bytes.len() as u64 > max_bytes {
        return Err(ErrorBody::new(
            ErrorCode::BadRequest,
            format!("cannot read text policy file {path}: it is over {max_bytes} bytes"),
        ));
    }
    let text = String::from_utf8(bytes).map_err(|e| {
        ErrorBody::new(
            ErrorCode::BadRequest,
            format!("cannot read text policy file {path}: {e}"),
        )
    })?;
    session.with_workspace_text_policy(&text)
}

/// A `fatal` line for a refusal, with its members (the `language` a second source was refused for) beside the code.
fn fatal_refusal(refused: &ErrorBody) -> ExitCode {
    let mut line =
        json!({"type": "fatal", "code": crate::cli_error::BAD_REQUEST, "message": refused.message});
    for (key, value) in &refused.fields {
        line[key] = value.clone();
    }
    let _ = emit(&line);
    ExitCode::from(
        crate::cli_error::CliError::new(crate::cli_error::BAD_REQUEST, &refused.message)
            .exit_status(),
    )
}

/// The longest accepted request line, newline excluded.
pub(crate) const MAX_REQUEST_BYTES: usize = 1 << 20;

enum Framed {
    Line(Vec<u8>),
    TooLarge,
}

/// Reads stdin on its own thread so requests queue while a parse runs, and answers `cancel` lines itself (see `pg_service::bounds`).
fn spawn_reader(session: Arc<Session>) -> std::sync::mpsc::Receiver<Framed> {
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
                } else if let Some(answered) = answer_cancel(&session, &buf) {
                    if emit_response(&answered).is_err() {
                        std::process::exit(1);
                    }
                    continue;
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

/// The answer to `line` when it is a well-formed `cancel` request; any other line is the main thread's.
fn answer_cancel(session: &Session, line: &[u8]) -> Option<Response> {
    let text = std::str::from_utf8(line).ok()?.trim();
    if peek_op(text).as_deref() != Some("cancel") {
        return None;
    }
    let request = Request::from_line(text).ok()?;
    let token = CancelToken::new();
    let response = pg_service::handle(
        session,
        request,
        &CallCtx {
            cancel: &token,
            marks: None,
        },
    );
    Some(response)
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

/// The transport command that ends the session; the process, not the core, owns its lifetime.
const SHUTDOWN: &str = "shutdown";

/// Returns the response and whether the process should exit after writing it.
fn handle_line(
    session: &Session,
    marks: &pg_service::SpellingMarks,
    line: &str,
) -> (Response, bool) {
    if peek_op(line).as_deref() == Some(SHUTDOWN) {
        return match Request::id_of_line(line) {
            Ok(id) => (Response::Bye(Bye { id }), true),
            Err(refused) => (*refused, false),
        };
    }
    let cancel = CancelToken::new();
    let response = match Request::from_line(line) {
        Ok(request) => pg_service::handle_framed(
            session,
            request,
            &CallCtx {
                cancel: &cancel,
                marks: Some(marks),
            },
            Some(Box::new(|frame| {
                let _ = emit_response(&frame);
            })),
        ),
        Err(refused) => *refused,
    };
    (response, false)
}

#[cfg(test)]
mod tests {
    use super::parse_grammar_arg;

    #[test]
    fn parse_grammar_arg_handles_bare_tagged_and_invalid_values() {
        assert_eq!(
            parse_grammar_arg("path/to/proj.fwdata").unwrap(),
            (None, "path/to/proj.fwdata".to_string())
        );
        assert_eq!(
            parse_grammar_arg("swh=path/to/proj.fwdata").unwrap(),
            (Some("swh".to_string()), "path/to/proj.fwdata".to_string())
        );
        assert_eq!(
            parse_grammar_arg("/dir/a=b/proj.fwdata").unwrap(),
            (None, "/dir/a=b/proj.fwdata".to_string())
        );
        assert!(parse_grammar_arg("").is_err());
        assert!(parse_grammar_arg("=proj.fwdata").is_err());
        assert!(parse_grammar_arg("swh=").is_err());
        assert!(parse_grammar_arg("s wh=proj.fwdata").is_err());
    }
}
