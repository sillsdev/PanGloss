#![allow(clippy::print_stderr, clippy::disallowed_methods)]
//! The dispatch table `main.rs::run` looks up by name, and the source `pangloss --describe` renders as JSON.

use std::process::ExitCode;

use serde::Serialize;

use crate::surface_detail::{
    command_detail, command_level, flag_detail, Level, ValueForm, ENVIRONMENT,
};

/// One flag a subcommand's hand-rolled parser recognizes.
#[derive(Clone, Copy, Serialize)]
pub(crate) struct FlagSpec {
    pub(crate) name: &'static str,
    pub(crate) takes_value: bool,
    pub(crate) summary: &'static str,
}

/// The shared `--out <path>` row: a command's main output, stdout when absent.
const fn out(summary: &'static str) -> FlagSpec {
    FlagSpec {
        name: "--out",
        takes_value: true,
        summary,
    }
}

/// One subcommand row: identity, help text, visibility, and its declared positional/flag surface.
pub(crate) struct CommandSpec {
    pub(crate) name: &'static str,
    pub(crate) summary: &'static str,
    pub(crate) hidden: bool,
    pub(crate) positionals: &'static [&'static str],
    pub(crate) flags: &'static [FlagSpec],
    /// The function `run()` actually calls for this row.
    pub(crate) handler: fn(&[String]) -> ExitCode,
}

impl CommandSpec {
    pub(crate) fn flag(&self, name: &str) -> Option<&FlagSpec> {
        self.flags.iter().find(|f| f.name == name)
    }
}

pub(crate) fn find_command(name: &str) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|c| c.name == name)
}

fn dispatch(
    name: &'static str,
    args: &[String],
    f: fn(&[String]) -> Result<(), String>,
) -> ExitCode {
    let handler_args = crate::cli_error::without_failure_json(name, args);
    crate::cli_error::finish(name, args, f(&handler_args))
}

fn dispatch_analyze_text(args: &[String]) -> ExitCode {
    dispatch(
        "analyze-text",
        args,
        crate::analyze_text_cmd::run_analyze_text,
    )
}
fn dispatch_batch(args: &[String]) -> ExitCode {
    dispatch("batch", args, crate::run_batch)
}
fn dispatch_cost_compare(args: &[String]) -> ExitCode {
    dispatch("cost-compare", args, crate::cost_compare::run_cost_compare)
}
fn dispatch_readings_histogram(args: &[String]) -> ExitCode {
    dispatch(
        "readings-histogram",
        args,
        crate::readings_histogram::run_readings_histogram,
    )
}
#[cfg(feature = "cost-calibration")]
fn dispatch_cost_calibrate(args: &[String]) -> ExitCode {
    dispatch(
        "cost-calibrate",
        args,
        crate::cost_calibrate::run_cost_calibrate,
    )
}
fn dispatch_generate(args: &[String]) -> ExitCode {
    dispatch("generate", args, crate::run_generate)
}
fn dispatch_why_not(args: &[String]) -> ExitCode {
    dispatch("why-not", args, crate::why_not_cmd::run_why_not)
}
fn dispatch_parse(args: &[String]) -> ExitCode {
    dispatch("parse", args, crate::run_parse)
}
fn dispatch_serve(args: &[String]) -> ExitCode {
    crate::serve::run_serve(args)
}
fn dispatch_import(args: &[String]) -> ExitCode {
    dispatch("import", args, crate::run_import)
}
fn dispatch_export_hc_xml(args: &[String]) -> ExitCode {
    crate::export_hc_xml_cmd::run_export_hc_xml(args)
}
fn dispatch_facts(args: &[String]) -> ExitCode {
    crate::facts_cmd::run_facts(args)
}
#[cfg(feature = "old-fst")]
fn dispatch_fst_health(args: &[String]) -> ExitCode {
    dispatch("fst-health", args, crate::fst_health::run_fst_health)
}
#[cfg(feature = "foma-tools")]
fn dispatch_screen(args: &[String]) -> ExitCode {
    dispatch("screen", args, crate::screen_cmd::run_screen)
}
#[cfg(feature = "old-fst")]
fn dispatch_fst_verify(args: &[String]) -> ExitCode {
    dispatch("fst-verify", args, crate::fst_verify::run_fst_verify)
}
fn dispatch_grammar_health(args: &[String]) -> ExitCode {
    dispatch(
        "grammar-health",
        args,
        crate::grammar_health::run_grammar_health,
    )
}
#[cfg(feature = "old-fst")]
fn dispatch_coverage(args: &[String]) -> ExitCode {
    dispatch("coverage", args, crate::coverage::run_coverage)
}
#[cfg(feature = "old-fst")]
fn dispatch_plan_diagram(args: &[String]) -> ExitCode {
    dispatch("plan-diagram", args, crate::plan_diagram::run_plan_diagram)
}
#[cfg(feature = "old-fst")]
fn dispatch_make_report(args: &[String]) -> ExitCode {
    dispatch("make-report", args, crate::make_report::run_make_report)
}
fn dispatch_stats_cache(args: &[String]) -> ExitCode {
    dispatch("stats-cache", args, crate::stats_cmd::run_stats_cache)
}
fn dispatch_stats(args: &[String]) -> ExitCode {
    let result = crate::stats_cmd::run_stats(args).map_err(|error| match error {
        crate::stats_cmd::StatsCommandError::MissingObjectFacts => {
            crate::cli_error::missing_prerequisite(
                &error,
                Some("run batch with --stats and the full --stats-profile to record per-object facts"),
            )
        }
        other => other.to_string(),
    });
    crate::cli_error::finish("stats", args, result)
}
fn dispatch_phonology_examples(args: &[String]) -> ExitCode {
    dispatch(
        "phonology-examples",
        args,
        crate::phonology_examples::run_phonology_examples,
    )
}
#[cfg(feature = "old-fst")]
fn dispatch_recipe_optimize(args: &[String]) -> ExitCode {
    dispatch("recipe-optimize", args, |args| {
        crate::recipe_optimize::run_recipe_optimize(args).map_err(String::from)
    })
}
#[cfg(feature = "old-fst")]
fn dispatch_recipe_optimize_child(args: &[String]) -> ExitCode {
    dispatch("__recipe-optimize-child", args, |args| {
        crate::recipe_optimize::run_recipe_optimize(args).map_err(String::from)
    })
}
#[cfg(feature = "old-fst")]
fn dispatch_compile_worker_child(args: &[String]) -> ExitCode {
    dispatch("__compile-worker-child", args, |args| {
        crate::cli_args::parse("__compile-worker-child", args)?;
        let stdin = std::io::stdin();
        let stdout = std::io::stdout();
        pg_foma_backend::worker::run_worker_child(stdin.lock(), stdout.lock())
            .map_err(|e| e.to_string())
    })
}

/// The top-level identity and command document printed by `pangloss --describe`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Describe {
    schema: &'static str,
    schema_version: u32,
    binary: &'static str,
    facts: FactsDescribe,
    interfaces: InterfacesDescribe,
    commands: Vec<CommandOut>,
    /// Environment variables the binary reads; experimental developer knobs and cache roots.
    environment: &'static [crate::surface_detail::EnvVar],
}

/// A flag row as `--describe` prints it: the declared name, value flag and summary, then the additive keys of `surface_detail`.
#[derive(Serialize)]
struct FlagOut {
    #[serde(flatten)]
    spec: FlagSpec,
    #[serde(flatten)]
    detail: FlagDetailOut,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FlagDetailOut {
    #[serde(skip_serializing_if = "Option::is_none")]
    value_type: Option<&'static str>,
    #[serde(rename = "enum", skip_serializing_if = "<[_]>::is_empty")]
    values: &'static [&'static str],
    #[serde(skip_serializing_if = "Option::is_none")]
    default: Option<&'static str>,
    value_form: ValueForm,
    repeatable: bool,
    level: Level,
}

#[derive(Serialize)]
struct ExitCodeOut {
    code: u8,
    meaning: &'static str,
}

/// A command row as `--describe` prints it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CommandOut {
    name: &'static str,
    summary: &'static str,
    hidden: bool,
    positionals: &'static [&'static str],
    flags: Vec<FlagOut>,
    level: Level,
    output_schema: &'static [crate::formats::Format],
    exit_codes: Vec<ExitCodeOut>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    error_codes: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    example: Option<&'static str>,
}

fn command_out(spec: &'static CommandSpec) -> CommandOut {
    let level = command_level(spec.name).unwrap_or_else(|| {
        panic!(
            "surface_detail::command_level has no row for `{}`",
            spec.name
        )
    });
    let detail = command_detail(spec.name);
    CommandOut {
        name: spec.name,
        summary: spec.summary,
        hidden: spec.hidden,
        positionals: spec.positionals,
        flags: spec
            .flags
            .iter()
            .map(|flag| {
                let d = flag_detail(spec.name, flag.name).unwrap_or_else(|| {
                    panic!(
                        "surface_detail has no entry for `{} {}`",
                        spec.name, flag.name
                    )
                });
                FlagOut {
                    spec: *flag,
                    detail: FlagDetailOut {
                        value_type: d.value_type,
                        values: d.values,
                        default: d.default,
                        value_form: if flag.takes_value {
                            d.value_form
                        } else {
                            ValueForm::None
                        },
                        repeatable: d.repeatable,
                        level: d.level.unwrap_or(level),
                    },
                }
            })
            .collect(),
        level,
        output_schema: detail.output_schema,
        exit_codes: detail
            .exit_codes
            .iter()
            .map(|(code, meaning)| ExitCodeOut {
                code: *code,
                meaning,
            })
            .collect(),
        error_codes: detail
            .error_codes
            .iter()
            .chain(detail.engine_error_codes)
            .copied()
            .collect(),
        example: detail.example,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FactsDescribe {
    format: &'static str,
    schema_version: u32,
    application_id: i64,
    context_schema: &'static str,
    context_schema_version: u32,
    stats_manifest_version: u32,
}

/// The `--describe` document version; additive capabilities such as `interfaces.batchTsv` do not change it.
pub(crate) const DESCRIBE_SCHEMA_VERSION: u32 = 2;

/// Wire-protocol versions this binary speaks, so a host can gate on them before launching a mode.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InterfacesDescribe {
    /// The serve stream's declared format; its `ready` line carries the same `schema` and `schemaVersion`.
    serve: crate::formats::Format,
    batch_tsv: crate::formats::Format,
    diagnostic: serde_json::Value,
    why_not: WhyNotDescribe,
    serve_ops: serde_json::Value,
    /// The error document a failing `--json` command prints on stdout, and the codes every command shares.
    error: serde_json::Value,
}

/// The why-not capability. A binary without the `whyNot` key (or without the `why-not` command row) cannot answer why-not and a host must refuse; `ids` says every id in a report is a `grammar.xml` id or a typed absence, which is a promise earlier why-not builds did not make.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WhyNotDescribe {
    schema: &'static str,
    ids: &'static str,
    suite_rows: bool,
    /// `--expect-json` accepts a choice that carries only a `guid`, so a host can refuse on a build that needs a morpheme id.
    expect_guid_choices: bool,
    /// The failure kinds answered today; any other kind is `unknown`.
    kinds: Vec<String>,
}

fn interfaces() -> InterfacesDescribe {
    InterfacesDescribe {
        serve: crate::formats::SERVE,
        batch_tsv: crate::formats::BATCH_TSV,
        diagnostic: crate::diagnostic::describe(),
        why_not: WhyNotDescribe {
            schema: pg_parse::why_not::SCHEMA,
            ids: "grammar-xml",
            suite_rows: true,
            expect_guid_choices: true,
            kinds: pg_parse::why_not::FailureKind::answered(),
        },
        serve_ops: serde_json::json!({
            "parse": pg_service::ops::parse::describe(),
            "generate": pg_service::ops::generate::describe(),
            "effects": pg_service::ops::effects::describe(),
            "inventory": pg_service::ops::inventory::describe(),
            "match": pg_service::ops::match_::describe(),
            "segment": pg_service::ops::segment::describe(),
        }),
        error: serde_json::json!({
            "schema": "pangloss.error",
            "schemaVersion": crate::cli_error::SCHEMA_VERSION,
            "sharedCodes": crate::cli_error::SHARED_CODES,
            "outOfMemoryExit": pg_cost::oom::OUT_OF_MEMORY_EXIT,
            "outOfMemoryCode": "run.out-of-memory",
        }),
    }
}

fn describe_doc() -> Describe {
    Describe {
        schema: crate::formats::DESCRIBE.schema,
        schema_version: DESCRIBE_SCHEMA_VERSION,
        binary: "pangloss",
        facts: FactsDescribe {
            format: pg_facts::FACT_FORMAT,
            schema_version: pg_facts::FACT_SCHEMA_VERSION,
            application_id: pg_facts::APPLICATION_ID,
            context_schema: pg_facts::FACTS_CONTEXT_SCHEMA,
            context_schema_version: pg_facts::FACTS_CONTEXT_SCHEMA_VERSION,
            stats_manifest_version: pg_facts::STATS_MANIFEST_FORMAT_VERSION,
        },
        interfaces: interfaces(),
        commands: COMMANDS.iter().map(command_out).collect(),
        environment: ENVIRONMENT,
    }
}

/// Prints `COMMANDS` as JSON, hidden rows marked `"hidden": true` rather than omitted.
pub(crate) fn run_describe(args: &[String]) -> ExitCode {
    if let Some(extra) = args.first() {
        return top_usage_error(&format!("--describe takes no arguments, got `{extra}`"));
    }
    match serde_json::to_string_pretty(&describe_doc()) {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("pangloss: serialize surface: {e}");
            ExitCode::FAILURE
        }
    }
}

const ANALYZE_TEXT_FLAGS: &[FlagSpec] = &[
    crate::cli_error::FAILURE_JSON_FLAG,
    FlagSpec { name: "--word-mem-cap-mib", takes_value: true, summary: "counted MiB of retained per-word parser state (default 100; 0 unbounded)" },
    FlagSpec {
        name: "--profile",
        takes_value: true,
        summary: "the Segmentation profile: a writing-system .ldml or a JSON profile (required)",
    },
    FlagSpec {
        name: "--pack",
        takes_value: true,
        summary: "<language>=<grammar>: a Language Pack to check every Occurrence against; repeatable, one per language",
    },
    FlagSpec {
        name: "--dictionary",
        takes_value: true,
        summary: "<language>=<prefix>: a Dictionary pack (<prefix>.aff, .dic and .pgdict.json) to check every Occurrence against; repeatable",
    },
    FlagSpec {
        name: "--max-suggestion-chars",
        takes_value: true,
        summary: "longest rejected form, in characters, that is searched for suggestions (default 64); longer is incomplete",
    },
    FlagSpec {
        name: "--work-cap",
        takes_value: true,
        summary: "N or \"unbounded\"; the work steps one word may spend in each pack (default: 5000000000)",
    },
    FlagSpec {
        name: "--word-timeout-ms",
        takes_value: true,
        summary: "wall-clock deadline per word and pack; a search it stops is reported incomplete",
    },
    FlagSpec {
        name: "--max-checked-occurrences",
        takes_value: true,
        summary: "check at most N Occurrences over all texts; the rest are reported unattempted",
    },
    FlagSpec {
        name: "--max-alternatives",
        takes_value: true,
        summary: "Segmentation alternatives kept per Occurrence (default: 16); more is reported incomplete",
    },
    FlagSpec {
        name: "--all-readings",
        takes_value: false,
        summary: "also enumerate alternatives for an Occurrence whose primary split is already analysed",
    },
    crate::diagnostics_out::FLAG,
];

const BATCH_FLAGS: &[FlagSpec] = &[
    crate::cli_error::FAILURE_JSON_FLAG,
    out("the batch TSV path (default stdout); --start resumes by appending to it, so it needs --out"),
    crate::diagnostic::FLAGS[0],
    crate::diagnostic::FLAGS[1],
    crate::diagnostic::FLAGS[2],
    crate::diagnostic::FLAGS[3],
    crate::diagnostic::FLAGS[4],
    crate::diagnostic::FLAGS[5],

    #[cfg(feature = "old-fst")]
    FlagSpec {
        name: "--engine",
        takes_value: true,
        summary: "hc|fst (default hc); adds JSON completion metadata; fst needs foma-tools, --threads 1, --work-cap unbounded, --word-mem-cap-mib 0 and --capture-cap-mib unbounded; no fallback; FST has no per-word deadline or process RSS bound: use an external watchdog with a deadline and memory ceiling",
    },
    #[cfg(not(feature = "old-fst"))]
    FlagSpec {
        name: "--engine",
        takes_value: true,
        summary: "hc (default hc); adds JSON completion metadata",
    },
    FlagSpec { name: "--word-mem-cap-mib", takes_value: true, summary: "counted MiB of retained per-word parser state (default 100; 0 unbounded); writes MEMCAP when reached" },
    FlagSpec {
        name: "--work-cap",
        takes_value: true,
        summary: "N or \"unbounded\"; the work steps one word may spend in analysis (default: 5000000000); confirmation may spend one sixteenth more",
    },
    FlagSpec {
        name: "--capture-cap-mib",
        takes_value: true,
        summary: "N or \"unbounded\"; MiB of affix-matching capture state one word may hold at once (default: 256); a word that reaches it writes a MEMCAP row",
    },
    FlagSpec {
        name: "--word-timeout-ms",
        takes_value: true,
        summary: "wall-clock deadline per word, independent of --work-cap",
    },
    FlagSpec {
        name: "--threads",
        takes_value: true,
        summary: "thread count; 1 keeps the crash-resumable sequential writer",
    },
    FlagSpec {
        name: "--start",
        takes_value: true,
        summary: "0-based resume index; skips already-completed words and appends to <out.tsv>",
    },
    FlagSpec {
        name: "--analyses",
        takes_value: true,
        summary: "write FieldWorks ParseAnalysis JSONL rows to this sidecar path",
    },
    FlagSpec {
        name: "--morph-spans",
        takes_value: false,
        summary: "add per-morph surface spans (morphSpans) to each --analyses reading; requires --analyses, off the prefilter and fst paths; combines with --stats",
    },
    FlagSpec {
        name: "--rules-fired",
        takes_value: false,
        summary: "add the rules each --analyses reading's derivation applied (rulesFired), in firing order with the template slot each affix filled; requires --analyses, off the prefilter and fst paths; combines with --stats",
    },
    FlagSpec {
        name: "--retire",
        takes_value: true,
        summary: "comma-separated entry or allomorph guids: what-if-retire; parse with them deleted in memory and write one pangloss.retire row per word to --retire-out; needs a .fwdata, .fwbackup or snapshot .json grammar",
    },
    FlagSpec {
        name: "--retire-out",
        takes_value: true,
        summary: "the pangloss.retire JSONL report path for --retire; no batch TSV is written",
    },
    FlagSpec {
        name: "--without",
        takes_value: true,
        summary: "comma-separated guids of lexical entries, allomorphs, phonological rules, compound rules, affix templates or ad hoc co-occurrence rules to leave out: parse as if they were deleted from the grammar; a template slot or any other object, or an unknown guid, is an error naming its kind; needs a .fwdata, .fwbackup or snapshot .json grammar",
    },
    FlagSpec {
        name: "--query-fields",
        takes_value: false,
        summary: "add readingCount, a typed failure, and per-morph entry and signature (plus a reading signature) to each --analyses row; requires --analyses",
    },
    FlagSpec {
        name: "--result-cache",
        takes_value: true,
        summary: "<dir>|auto: replay rows of an unchanged grammar, options and word from a size-capped cache; requires --analyses, refuses --stats, --cache, --partials, --start, --prefilter, --engine, --cost-column, --phase-marks and --trace-*; refuses an <out.tsv> or --analyses path that is the grammar or word list; keyed by the grammar bytes and the running executable's bytes",
    },
    FlagSpec {
        name: "--result-cache-max-mib",
        takes_value: true,
        summary: "cache size bound in MiB (default 256); least recently used grammars are evicted",
    },
    FlagSpec {
        name: "--guess",
        takes_value: true,
        summary: "retry an out-of-lexicon empty analysis via the lexical-pattern guesser; =false turns it off; overrides the project's <HC><GuessRoots> (default true), which applies when the flag is absent",
    },
    FlagSpec {
        name: "--remove-redundant-deletion-unapplications",
        takes_value: true,
        summary: "Machine's RemoveRedundantDeletionUnapplications, on by default: a rule that deletes one segment, with one subrule, skips the analysis re-insertions another position already builds; =false restores the unpruned search, which also finds a deletion stacked twice only because an unrelated rule's optional node adds a position (docs/formats/hc-mechanics.md); =false is refused with --stats and the flag is refused with --engine=fst",
    },
    FlagSpec {
        name: "--partials",
        takes_value: true,
        summary: "append up to K same-pass rejection summaries as JSON (K=1..3); requires --prefilter off",
    },
    FlagSpec {
        name: "--work-columns",
        takes_value: false,
        summary: "append each word's work_steps (its deterministic work) to its TSV row",
    },
    FlagSpec {
        name: "--cost-column",
        takes_value: false,
        summary: "append each word's work_steps and then its fixed-weight parse cost, the last field; compare two runs with cost-compare",
    },
    FlagSpec {
        name: "--no-flush",
        takes_value: false,
        summary: "with --threads 1, keep rows buffered instead of flushing after each word; same file at exit, no crash-resume; for instruction counting",
    },
    FlagSpec {
        name: "--phase-marks",
        takes_value: false,
        summary: "with --threads 1, start and join a spinning thread before the first word and after the last, so a PMC trace can count the parse apart from the grammar load; for instruction-compare",
    },
    #[cfg(feature = "cost-calibration")]
    FlagSpec {
        name: "--word-phase-marks",
        takes_value: false,
        summary: "with --phase-marks, mark each parse/prefilter call instead of the whole batch; needs --threads 1, --start 0 and no --stats; report-only calibration PMC counts",
    },
    FlagSpec {
        name: "--stats",
        takes_value: false,
        summary: "record batch statistics in the stats cache (full profile by default)",
    },
    FlagSpec { name: "--stats-profile", takes_value: true, summary: "full|word-only (requires --stats); word-only records per-word timing, work and outcomes, omitting object, gate and prune counters" },
    FlagSpec { name: "--cache-pack", takes_value: false, summary: "compress facts at rest, leaving word rows directly readable (requires full stats)" },
    FlagSpec { name: "--stats-compact", takes_value: false, summary: "retain object totals without allomorph/stratum dimensions (requires full stats)" },
    FlagSpec {
        name: "--cache",
        takes_value: true,
        summary: "stats cache path override (with --stats)",
    },
    FlagSpec {
        name: "--stats-manifest",
        takes_value: true,
        summary: "publish a frozen stats-run manifest after the stats cache commits",
    },
    FlagSpec {
        name: "--always-enforce-final-templates",
        takes_value: true,
        summary: "enforce template order even where partial-rule rescue would allow interleaving; =false turns it off; overrides the project's <HC><MakePartialsFinal>, which applies when the flag is absent",
    },
    #[cfg(feature = "old-fst")]
    FlagSpec {
        name: "--prefilter",
        takes_value: true,
        summary: "auto|on|off (default off); on is a verification and measurement mode: no warm-up, calibration, budget or minimum batch length, every stage that is valid for the grammar runs on every word (a stage that is not valid is off with its reason) and the whole construction is paid whatever the batch length; auto lets a load-time calibration decide whether a rule-admission filter and a tiled whole-word test, built from the grammar, narrow each word's parse; needs the foma-tools build feature (auto and on); refused with --stats and --word-timeout-ms; --work-columns and --cost-column give the work the selected pipeline spent; prints PREFILTER and PREFILTER-TOTAL lines on stderr; the gate prices parses in full parser work (auto and on turn the cost meter on, with or without --cost-column, so the decision line is the same either way; auto turns it off again after the calibration unless --cost-column is given); analyses equal off on every word whose parse completes in both modes, and a word that is incomplete in either mode (work cap, capture cap) can have a different partial list; batches under 512 words stay plain",
    },
    crate::diagnostics_out::FLAG,
];

const WHY_NOT_FLAGS: &[FlagSpec] = &[
    out("the suite form only: write the answer lines (JSONL) to this path (default stdout)"),
    FlagSpec {
        name: "--expect",
        takes_value: true,
        summary: "one candidate, repeatable: grammar.xml morpheme ids (NCNames, so no `,`, `|` or `@`) in surface order, `,` between positions, `|` between choices at a position; an id several morphemes share is refused, use --expect-guid",
    },
    FlagSpec {
        name: "--allomorphs",
        takes_value: true,
        summary: "pin allomorphs by grammar.xml allomorph id: `a1,,a3|a4` gives one id per choice of the preceding --expect, an empty token leaving that choice unpinned",
    },
    FlagSpec {
        name: "--expect-guid",
        takes_value: true,
        summary: "one candidate by FieldWorks identity, repeatable: entryGuid:msaGuid per choice, same `,` and `|` shape",
    },
    FlagSpec {
        name: "--expect-json",
        takes_value: true,
        summary: "file or - : a JSON array of candidates, each an array of positions, each an array of {morpheme, guid?} choices",
    },
    FlagSpec {
        name: "--json",
        takes_value: false,
        summary: "write the pangloss.whynot report (docs/formats/why-not.md)",
    },
    FlagSpec {
        name: "--work-cap",
        takes_value: true,
        summary: "N|unbounded: bound the parser work spent on each concrete morph sequence; a hit answers unknown with stop work_cap",
    },
    FlagSpec {
        name: "--word-timeout-ms",
        takes_value: true,
        summary: "bound the time spent on each concrete morph sequence; a hit answers unknown with stop deadline",
    },
    crate::diagnostics_out::FLAG,
];

const GENERATE_FLAGS: &[FlagSpec] = &[
    crate::cli_error::FAILURE_JSON_FLAG,
    FlagSpec {
        name: "--request",
        takes_value: true,
        summary: "versioned exact FieldWorks entry/MSA JSON request; a formGuid on the root or a stem morpheme runs only the seeds using that form, on an affix it is refused",
    },
    FlagSpec {
        name: "--requests",
        takes_value: true,
        summary: "JSONL file of `serve` generate requests (`-` reads stdin); one response row per line on stdout, in order; a bad line is an error row and the batch continues",
    },
    FlagSpec {
        name: "--attested",
        takes_value: true,
        summary: "with --requests: a word list, one word per line; every surface in every row gets attested true/false (NFD comparison) unless the row sends its own attestedWords or attestedWordsFile",
    },
    FlagSpec {
        name: "--out",
        takes_value: true,
        summary: "with --requests: write every row to this JSONL file and print only a bounded summary (counts per status and cause, the first none rows, the out path, and complete:false with how to resume when capped); without it rows go to stdout",
    },
    FlagSpec {
        name: "--append",
        takes_value: false,
        summary: "with --out: append to the file instead of replacing it, to extend a capped run",
    },
    FlagSpec {
        name: "--max-rows",
        takes_value: true,
        summary: "with --requests: stop after the input line that brings the rows written to N or more, when input remains; the summary gives nextLine",
    },
    FlagSpec {
        name: "--start-line",
        takes_value: true,
        summary: "with --requests: skip input lines before this 1-based line, to resume a capped run",
    },
    FlagSpec {
        name: "--trace-all",
        takes_value: false,
        summary: "with --requests: every `target` row carries trace and per-surface rule steps, not only its none rows",
    },
    crate::diagnostics_out::FLAG,
];

const SERVE_FLAGS: &[FlagSpec] = &[
    FlagSpec { name: "--word-mem-cap-mib", takes_value: true, summary: "counted MiB of retained per-word parser state (default 100; 0 unbounded)" },
    FlagSpec {
        name: "--project",
        takes_value: true,
        summary: "the .fwdata project or pg-snapshot .json to load and compile once (required)",
    },
    FlagSpec {
        name: "--work-cap",
        takes_value: true,
        summary: "N|unbounded; the work steps one word may spend in analysis (default 5000000000); confirmation may spend one sixteenth more",
    },
    FlagSpec {
        name: "--word-timeout-ms",
        takes_value: true,
        summary: "bound HC word search wall-clock time per word",
    },
    FlagSpec {
        name: "--guess",
        takes_value: true,
        summary: "force the root guesser on, or off with =false, as `parse --guess`",
    },
    FlagSpec {
        name: "--remove-redundant-deletion-unapplications",
        takes_value: true,
        summary: "the batch/parse flag of the same name: Machine's RemoveRedundantDeletionUnapplications, on by default, =false for exact pre-pruning behaviour",
    },
    FlagSpec {
        name: "--timing",
        takes_value: false,
        summary:
            "add phase timings (import, compile on the ready line; parse, render on each result)",
    },
];

const PARSE_FLAGS: &[FlagSpec] = &[
    FlagSpec {
        name: "--without",
        takes_value: true,
        summary: "comma-separated guids of lexical entries, allomorphs, phonological rules, compound rules, affix templates or ad hoc co-occurrence rules to leave out: parse as if they were deleted from the grammar; a template slot or any other object, or an unknown guid, is an error naming its kind; needs a .fwdata, .fwbackup or snapshot .json grammar",
    },
    crate::diagnostic::FLAGS[0],
    crate::diagnostic::FLAGS[1],
    crate::diagnostic::FLAGS[2],
    crate::diagnostic::FLAGS[3],
    crate::diagnostic::FLAGS[4],
    crate::diagnostic::FLAGS[5],

    FlagSpec { name: "--word-mem-cap-mib", takes_value: true, summary: "counted MiB of retained per-word parser state (default 100; 0 unbounded)" },
    FlagSpec {
        name: "--work-cap",
        takes_value: true,
        summary: "N|unbounded; the work steps one word may spend in analysis (default 5000000000); confirmation may spend one sixteenth more",
    },
    FlagSpec {
        name: "--word-timeout-ms",
        takes_value: true,
        summary: "bound HC word search wall-clock time",
    },
    FlagSpec {
        name: "--trace",
        takes_value: true,
        summary: "trace to stdout, or to a file with --trace=<file>",
    },
    FlagSpec {
        name: "--json",
        takes_value: false,
        summary: "write the trace as JSON instead of text (requires --trace)",
    },
    FlagSpec {
        name: "--rule-costs",
        takes_value: true,
        summary: "[=N]; print a ruleCosts: JSON line after the parse line: the N (default 8) objects that reserved the most work steps, so a word the parser stops on shows which rule spent the budget",
    },
    FlagSpec {
        name: "--trace-details",
        takes_value: false,
        summary: "emit the opt-in Try-a-Word-style JSON envelope (requires --trace and --json)",
    },
    FlagSpec {
        name: "--gloss",
        takes_value: false,
        summary: "print a Leipzig gloss line per analysis",
    },
    FlagSpec {
        name: "--natural-gloss",
        takes_value: true,
        summary: "eng; print a natural-language realization line per analysis",
    },
    FlagSpec {
        name: "--realize-map",
        takes_value: true,
        summary: "explicit --natural-gloss sidecar map path override",
    },
    FlagSpec {
        name: "--guess",
        takes_value: true,
        summary: "retry an out-of-lexicon empty analysis via the lexical-pattern guesser; =false turns it off; overrides the project's <HC><GuessRoots> (default true), which applies when the flag is absent",
    },
    FlagSpec {
        name: "--remove-redundant-deletion-unapplications",
        takes_value: true,
        summary: "Machine's RemoveRedundantDeletionUnapplications, on by default: a rule that deletes one segment, with one subrule, skips the analysis re-insertions another position already builds; =false restores the unpruned search, which also finds a deletion stacked twice only because an unrelated rule's optional node adds a position (docs/formats/hc-mechanics.md); =false is refused with --stats and the flag is refused with --engine=fst",
    },
    crate::diagnostics_out::FLAG,
];

const IMPORT_FLAGS: &[FlagSpec] = &[
    crate::cli_error::FAILURE_JSON_FLAG,
    out("write the snapshot JSON to this path (default stdout)"),
    crate::diagnostics_out::FLAG,
];

const PHONOLOGY_EXAMPLES_FLAGS: &[FlagSpec] = &[
    crate::cli_error::FAILURE_JSON_FLAG,
    out("write the result JSON to this path (default stdout)"),
    crate::diagnostics_out::FLAG,
];

const EXPORT_HC_XML_FLAGS: &[FlagSpec] = &[
    FlagSpec {
        name: "--out",
        takes_value: true,
        summary: "write the XML to this new path instead of stdout; an existing file is never replaced",
    },
    FlagSpec {
        name: "--json",
        takes_value: false,
        summary: "write one pangloss.export-hc-xml result object to stdout (needs --out); refusals are listed in it",
    },
];

const FACTS_FLAGS: &[FlagSpec] = &[
    FlagSpec {
        name: "--out",
        takes_value: true,
        summary: "new SQLite facts artifact path; existing files are never replaced",
    },
    FlagSpec {
        name: "--context",
        takes_value: true,
        summary: "versioned facts identity context JSON",
    },
    FlagSpec {
        name: "--stats",
        takes_value: true,
        summary: "frozen statistics cache path (requires --stats-manifest)",
    },
    FlagSpec {
        name: "--stats-manifest",
        takes_value: true,
        summary: "manifest for the exact frozen batch stats run (requires --stats)",
    },
    FlagSpec {
        name: "--light",
        takes_value: false,
        summary:
            "omit the tables and rows Motif does not read, and declare each omission in the file",
    },
    FlagSpec {
        name: "--json",
        takes_value: false,
        summary: "write one machine-readable result object to stdout",
    },
];
#[cfg(feature = "foma-tools")]
const SCREEN_FLAGS: &[FlagSpec] = &[
    out("write the pangloss.screen-row JSONL rows to this path (default stdout)"),
    FlagSpec {
        name: "--summary-out",
        takes_value: true,
        summary: "write the pangloss.screen summary JSON to this path (required)",
    },
    FlagSpec {
        name: "--morphemes",
        takes_value: true,
        summary: "none (default); sets is refused until it is implemented",
    },
    FlagSpec {
        name: "--guess",
        takes_value: true,
        summary: "override the project's <HC><GuessRoots> as `batch --guess`; =false screens a guess-roots grammar (a no then means no reading without a guessed root, recorded in the summary's guessRoots); without the flag a guess-roots project is refused",
    },
    FlagSpec {
        name: "--query",
        takes_value: true,
        summary: "a pangloss.screen-queries JSON file: each named query of objects (kind, id, mayBeAbsent) adds maybe, no or undecided, uses and affected to every row",
    },
    FlagSpec {
        name: "--json",
        takes_value: false,
        summary: "on failure also print one pangloss.error document on stdout (it is always written to --summary-out once the paths are valid)",
    },
];
#[cfg(feature = "old-fst")]
const FST_HEALTH_FLAGS: &[FlagSpec] = &[
    crate::cli_error::FAILURE_JSON_FLAG,
    out("write the health JSON to this path (default stdout)"),
    FlagSpec {
        name: "--fst-strategy",
        takes_value: true,
        summary: "surface-enum, factored or auto",
    },
    FlagSpec {
        name: "--fst-auto-order",
        takes_value: true,
        summary: "ordered comma-separated construction strategies",
    },
    FlagSpec {
        name: "--fst-closure-work",
        takes_value: true,
        summary: "construction closure work allowance",
    },
    FlagSpec {
        name: "--fst-structural-work",
        takes_value: true,
        summary: "structural closure work allowance",
    },
    FlagSpec {
        name: "--fst-structural-bytes",
        takes_value: true,
        summary: "structural closure retained-byte allowance",
    },
    FlagSpec {
        name: "--fst-closure-depth",
        takes_value: true,
        summary: "construction closure depth allowance",
    },
    FlagSpec {
        name: "--fst-derivation-depth",
        takes_value: true,
        summary: "construction derivation depth allowance",
    },
    FlagSpec {
        name: "--fst-compound-depth",
        takes_value: true,
        summary: "construction compound depth allowance",
    },
    crate::diagnostics_out::FLAG,
];

#[cfg(feature = "old-fst")]
const FST_VERIFY_FLAGS: &[FlagSpec] = &[
    FlagSpec {
        name: "--out",
        takes_value: true,
        summary: "per-word TSV output (default stdout)",
    },
    FlagSpec {
        name: "--report-out",
        takes_value: true,
        summary: "write the JSON report (totals, identities and per-word verdicts) to this path",
    },
    FlagSpec {
        name: "--work-cap",
        takes_value: true,
        summary: "same per-word parser work allowance as batch",
    },
    FlagSpec {
        name: "--word-timeout-ms",
        takes_value: true,
        summary: "per-word deadline; stopped words are incomparable",
    },
    FlagSpec {
        name: "--word-mem-cap-mib",
        takes_value: true,
        summary: "parser retained-state allowance, 0 disables",
    },
    FlagSpec {
        name: "--capture-cap-mib",
        takes_value: true,
        summary: "matcher capture allowance, or unbounded",
    },
    FlagSpec {
        name: "--apply-path-cap",
        takes_value: true,
        summary: "FST proposal path allowance (default 1000000)",
    },
    FlagSpec {
        name: "--apply-candidate-cap",
        takes_value: true,
        summary: "FST candidate allowance (default 1000000)",
    },
    FlagSpec {
        name: "--always-enforce-final-templates",
        takes_value: true,
        summary: "enforce final templates on both parsers; optional =true|false",
    },
    FlagSpec {
        name: "--fst-strategy",
        takes_value: true,
        summary: "surface-enum, factored or auto",
    },
    FlagSpec {
        name: "--fst-auto-order",
        takes_value: true,
        summary: "ordered comma-separated construction strategies",
    },
    FlagSpec {
        name: "--fst-closure-work",
        takes_value: true,
        summary: "construction closure work allowance",
    },
    FlagSpec {
        name: "--fst-structural-work",
        takes_value: true,
        summary: "structural closure work allowance",
    },
    FlagSpec {
        name: "--fst-structural-bytes",
        takes_value: true,
        summary: "structural closure retained-byte allowance",
    },
    FlagSpec {
        name: "--fst-closure-depth",
        takes_value: true,
        summary: "construction closure depth allowance",
    },
    FlagSpec {
        name: "--fst-derivation-depth",
        takes_value: true,
        summary: "construction derivation depth allowance",
    },
    FlagSpec {
        name: "--fst-compound-depth",
        takes_value: true,
        summary: "construction compound depth allowance",
    },
    crate::diagnostics_out::FLAG,
];

const GRAMMAR_HEALTH_FLAGS: &[FlagSpec] = &[
    crate::cli_error::FAILURE_JSON_FLAG,
    out("write the health JSON to this path (default stdout)"),
    #[cfg(feature = "old-fst")]
    FlagSpec {
        name: "--fst-strategy",
        takes_value: true,
        summary: "surface-enum, factored or auto",
    },
    #[cfg(feature = "old-fst")]
    FlagSpec {
        name: "--fst-auto-order",
        takes_value: true,
        summary: "ordered comma-separated construction strategies",
    },
    #[cfg(feature = "old-fst")]
    FlagSpec {
        name: "--fst-closure-work",
        takes_value: true,
        summary: "construction closure work allowance",
    },
    #[cfg(feature = "old-fst")]
    FlagSpec {
        name: "--fst-structural-work",
        takes_value: true,
        summary: "structural closure work allowance",
    },
    #[cfg(feature = "old-fst")]
    FlagSpec {
        name: "--fst-structural-bytes",
        takes_value: true,
        summary: "structural closure retained-byte allowance",
    },
    #[cfg(feature = "old-fst")]
    FlagSpec {
        name: "--fst-closure-depth",
        takes_value: true,
        summary: "construction closure depth allowance",
    },
    #[cfg(feature = "old-fst")]
    FlagSpec {
        name: "--fst-derivation-depth",
        takes_value: true,
        summary: "construction derivation depth allowance",
    },
    #[cfg(feature = "old-fst")]
    FlagSpec {
        name: "--fst-compound-depth",
        takes_value: true,
        summary: "construction compound depth allowance",
    },
    #[cfg(feature = "old-fst")]
    FlagSpec {
        name: "--fst",
        takes_value: false,
        summary: "include FST-blocking grammar findings; finite inspection reports incomplete checks explicitly.",
    },
    FlagSpec {
        name: "--fw-project",
        takes_value: true,
        summary: "FieldWorks project/database name used for deep links.",
    },
    FlagSpec {
        name: "--log-guids",
        takes_value: false,
        summary: "append each item's FieldWorks GUID to its human-readable log title.",
    },
    FlagSpec {
        name: "--shadowed",
        takes_value: false,
        summary: "add the shadowed-alternates report: a grammar.allomorph.shadowed warning per proven alternate and the whole report under `shadowed_alternates`; act only on its removableGuids.",
    },
    FlagSpec {
        name: "--include-selectable",
        takes_value: false,
        summary: "with --shadowed, also list the selectable alternates (and live dead-continuation rows).",
    },
    FlagSpec {
        name: "--stored-analyses",
        takes_value: true,
        summary: "bounded (default): compare FieldWorks stored analyses until a fixed work budget is spent; all: compare every wordform; off: skip the comparison. It reports missing and extra Readings, with a per-wordform outcome under `stored_analysis_words`.",
    },
    FlagSpec {
        name: "--snapshot-out",
        takes_value: true,
        summary: "also write the grammar snapshot `import` would write (byte-identical) from the same import; .fwdata/.fwbackup input only.",
    },
    FlagSpec {
        name: "--facts-out",
        takes_value: true,
        summary: "also write the facts database `facts <that snapshot> --out --context` would write; needs --facts-context.",
    },
    FlagSpec {
        name: "--facts-context",
        takes_value: true,
        summary: "the facts context JSON, as `facts --context`; needs --facts-out.",
    },
    FlagSpec {
        name: "--facts-light",
        takes_value: false,
        summary: "write a light facts database, as `facts --light`; needs --facts-out.",
    },
];

#[cfg(feature = "old-fst")]
const COVERAGE_FLAGS: &[FlagSpec] = &[
    out("write the canonical JSON to this path (default: the human-readable summary on stdout, or JSON with --json)"),
    FlagSpec {
        name: "--json",
        takes_value: false,
        summary: "print canonical JSON to stdout instead of the human-readable summary",
    },
    FlagSpec {
        name: "--grammar",
        takes_value: true,
        summary: "also compute plan-node interaction coverage for this grammar",
    },
    crate::diagnostics_out::FLAG,
];

#[cfg(feature = "old-fst")]
const PLAN_DIAGRAM_FLAGS: &[FlagSpec] = &[
    out("write the diagram or JSON to this path (default stdout)"),
    FlagSpec {
        name: "--json",
        takes_value: false,
        summary: "print the plan document JSON instead of a mermaid diagram",
    },
    FlagSpec {
        name: "--full",
        takes_value: false,
        summary:
            "render every node, no sibling-leaf collapsing (mutually exclusive with --threshold)",
    },
    FlagSpec {
        name: "--threshold",
        takes_value: true,
        summary: "sibling-leaf collapse threshold (mutually exclusive with --full)",
    },
    crate::diagnostics_out::FLAG,
];

#[cfg(all(feature = "old-fst", feature = "developer-tools"))]
const MAKE_REPORT_FLAGS: &[FlagSpec] = &[
    crate::cli_error::FAILURE_JSON_FLAG,
    out("write the markdown report to this path (default stdout)"),
    FlagSpec {
        name: "--pack",
        takes_value: true,
        summary: "the built .pgpack artifact to report on",
    },
    FlagSpec {
        name: "--policy",
        takes_value: true,
        summary: "readiness threshold policy JSON override (default: policy_v1)",
    },
    FlagSpec {
        name: "--allow-unproven",
        takes_value: false,
        summary: "developer-tools only; force-compile and measure a capability-refused grammar",
    },
    crate::diagnostics_out::FLAG,
];
#[cfg(all(feature = "old-fst", not(feature = "developer-tools")))]
const MAKE_REPORT_FLAGS: &[FlagSpec] = &[
    crate::cli_error::FAILURE_JSON_FLAG,
    out("write the markdown report to this path (default stdout)"),
    FlagSpec {
        name: "--pack",
        takes_value: true,
        summary: "the built .pgpack artifact to report on",
    },
    FlagSpec {
        name: "--policy",
        takes_value: true,
        summary: "readiness threshold policy JSON override (default: policy_v1)",
    },
    crate::diagnostics_out::FLAG,
];

const STATS_CACHE_FLAGS: &[FlagSpec] = &[
    crate::cli_error::FAILURE_JSON_FLAG,
    FlagSpec {
        name: "--cache",
        takes_value: true,
        summary: "statistics cache path",
    },
    FlagSpec {
        name: "--out",
        takes_value: true,
        summary: "write an unpacked copy, leaving the source unchanged",
    },
];

const STATS_FLAGS: &[FlagSpec] = &[
    FlagSpec {
        name: "--stats-profile",
        takes_value: true,
        summary: "full|word-only, selects the default cache file when --cache is omitted",
    },
    FlagSpec {
        name: "--group",
        takes_value: true,
        summary: "word|object|allomorph|morpheme|group|never-fires|gate (default: object)",
    },
    FlagSpec {
        name: "--kind",
        takes_value: true,
        summary: "restrict to one ObjectKind",
    },
    FlagSpec {
        name: "--object",
        takes_value: true,
        summary: "restrict to one object's structural key",
    },
    FlagSpec {
        name: "--stratum",
        takes_value: true,
        summary: "restrict to one stratum's structural key",
    },
    FlagSpec {
        name: "--direction",
        takes_value: true,
        summary: "analysis|synthesis",
    },
    FlagSpec {
        name: "--word",
        takes_value: true,
        summary: "narrow to one word's own fact rows",
    },
    FlagSpec {
        name: "--top",
        takes_value: true,
        summary: "top N rows per kind after totals are computed",
    },
    FlagSpec {
        name: "--sort",
        takes_value: true,
        summary: "time|no-root|amp|uses|attempts (only for --group object)",
    },
    FlagSpec {
        name: "--exclude-censored",
        takes_value: false,
        summary: "exclude words whose run was capped/timed out/invalid-shape",
    },
    FlagSpec {
        name: "--wide",
        takes_value: false,
        summary: "append work (and, with --group object, work_steps)/not_applied/no_root/surface_mismatch/identity_quality columns; --group object|allomorph always ends with words, the distinct words with at least one use (uses counts appearances)",
    },
    FlagSpec {
        name: "--by-kind",
        takes_value: false,
        summary: "one section per kind, each with its share of the run's total time",
    },
    FlagSpec {
        name: "--json",
        takes_value: false,
        summary: "print JSON Lines rows (a meta line, then one row per result; requires --group) instead of the text table",
    },
    FlagSpec {
        name: "--cache",
        takes_value: true,
        summary: "stats cache path override",
    },
    FlagSpec {
        name: "--out",
        takes_value: true,
        summary: "write the report here instead of stdout",
    },
];

#[cfg(feature = "old-fst")]
const RECIPE_OPTIMIZE_FLAGS: &[FlagSpec] = &[
    crate::cli_error::FAILURE_JSON_FLAG,
    out("the directory the search writes its report and artifacts to (required)"),
    FlagSpec {
        name: "--seed",
        takes_value: true,
        summary: "deterministic search seed",
    },
    FlagSpec {
        name: "--candidates",
        takes_value: true,
        summary: "Budget::candidates",
    },
    FlagSpec {
        name: "--evaluations",
        takes_value: true,
        summary: "Budget::evaluations",
    },
    FlagSpec {
        name: "--elapsed-ns",
        takes_value: true,
        summary: "Budget::elapsed",
    },
    FlagSpec {
        name: "--build-ns",
        takes_value: true,
        summary: "Budget::build",
    },
    FlagSpec {
        name: "--memory-bytes",
        takes_value: true,
        summary: "Budget::memory; also the supervisor's kill threshold",
    },
    FlagSpec {
        name: "--confirmation-work",
        takes_value: true,
        summary: "Budget::confirmation; a call count, not nanoseconds",
    },
    FlagSpec {
        name: "--reserve-ns",
        takes_value: true,
        summary: "Budget::reserve; must not exceed --elapsed-ns",
    },
    FlagSpec {
        name: "--oracle-work-cap",
        takes_value: true,
        summary: "RuntimeBudget::oracle_work_cap override (default: RuntimeBudget's own default)",
    },
    FlagSpec {
        name: "--oracle-liveness-net-ms",
        takes_value: true,
        summary: "aborts the run (never excludes a word) if a word runs past this deadline",
    },
    FlagSpec {
        name: "--oracle-memory-ceiling-bytes",
        takes_value: true,
        summary: "aborts the run if exceeded; never classifies a word",
    },
    FlagSpec {
        name: "--search-all-families",
        takes_value: false,
        summary: "search every backend family regardless of the compositional-topology heuristic",
    },
    crate::diagnostics_out::FLAG,
];

const READINGS_HISTOGRAM_FLAGS: &[FlagSpec] = &[
    FlagSpec {
        name: "--json",
        takes_value: false,
        summary: "print the histogram as one JSON object",
    },
    FlagSpec {
        name: "--grammar",
        takes_value: true,
        summary: "also report each Reading's kinds of object (lex_entry, morph_rule, guessed_root, unresolved) and how each later Reading differs from the first entry of the sorted signature (not the first parse); the grammar must be the one the batch ran",
    },
    FlagSpec {
        name: "--limit",
        takes_value: true,
        summary: "with --grammar, list at most N words that have several Readings (default 100); the counts always cover every word",
    },
    crate::diagnostics_out::FLAG,
];

const COST_COMPARE_FLAGS: &[FlagSpec] = &[FlagSpec {
    name: "--json",
    takes_value: false,
    summary: "print the comparison as one JSON object",
}];

#[cfg(feature = "cost-calibration")]
const COST_CALIBRATE_FLAGS: &[FlagSpec] = &[
    crate::cli_error::FAILURE_JSON_FLAG,
    FlagSpec {
        name: "--words",
        takes_value: true,
        summary: "how many evenly spaced words to measure (default 40)",
    },
    FlagSpec {
        name: "--targets",
        takes_value: true,
        summary: "fit idx<TAB>instructions rows instead of wall time",
    },
    FlagSpec {
        name: "--counts-out",
        takes_value: true,
        summary: "write the counts paired with --targets instructions to this TSV",
    },
    FlagSpec {
        name: "--fit-counts",
        takes_value: false,
        summary: "fit weights from counts TSVs given as arguments instead of measuring",
    },
    FlagSpec {
        name: "--parse-only",
        takes_value: false,
        summary: "parse the sample without the cost meter, to time it",
    },
    FlagSpec {
        name: "--keep-capped",
        takes_value: false,
        summary: "keep words that reached the work cap in the sample",
    },
    FlagSpec {
        name: "--work-cap",
        takes_value: true,
        summary: "N or \"unbounded\"; the work steps one word may spend",
    },
    FlagSpec {
        name: "--prefilter",
        takes_value: true,
        summary: "on or off; auto is refused because one word's cost would depend on the list",
    },
];

pub(crate) const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        name: "analyze-text",
        summary: "Segment text files and report per-Occurrence Language Pack evidence and per-text and corpus counts as JSON (docs/text-analysis-format.md).",
        hidden: false,
        positionals: &["text-file..."],
        flags: ANALYZE_TEXT_FLAGS,
        handler: dispatch_analyze_text,
    },
    CommandSpec {
        name: "batch",
        summary: "Parse every word in a word list against a grammar and write a batch TSV.",
        hidden: false,
        positionals: &["grammar", "words.txt"],
        flags: BATCH_FLAGS,
        handler: dispatch_batch,
    },
    CommandSpec {
        name: "cost-compare",
        summary: "Compare two `batch --cost-column` runs of one word list: better, worse or no clear change, independent of machine load.",
        hidden: false,
        positionals: &["before.tsv", "after.tsv"],
        flags: COST_COMPARE_FLAGS,
        handler: dispatch_cost_compare,
    },
    CommandSpec {
        name: "readings-histogram",
        summary: "Count the words of a `batch` TSV by how many Readings each has (0, 1, 2, ...); words that did not finish ok are counted apart.",
        hidden: false,
        positionals: &["batch.tsv"],
        flags: READINGS_HISTOGRAM_FLAGS,
        handler: dispatch_readings_histogram,
    },
    #[cfg(feature = "cost-calibration")]
    CommandSpec {
        name: "cost-calibrate",
        summary: "Suggest new fixed cost weights from per-word timing or instruction counts.",
        hidden: true,
        positionals: &["grammar|counts.tsv", "words.txt?", "counts.tsv..."],
        flags: COST_CALIBRATE_FLAGS,
        handler: dispatch_cost_calibrate,
    },
    CommandSpec {
        name: "generate",
        summary: "Generate from HC XML MorphemeId selectors, an exact FieldWorks entry/MSA request, or a JSONL batch of such requests (`--requests`); a request lists morphemes in generation order, not surface order.",
        hidden: false,
        positionals: &["grammar", "root-morpheme-id?", "other-morpheme-id..."],
        flags: GENERATE_FLAGS,
        handler: dispatch_generate,
    },
    CommandSpec {
        name: "parse",
        summary: "Parse, and optionally trace/gloss/realize, a single word against a grammar.",
        hidden: false,
        positionals: &["grammar", "word"],
        flags: PARSE_FLAGS,
        handler: dispatch_parse,
    },
    CommandSpec {
        name: "why-not",
        summary: "Explain why a word is not parsed along given morph candidates: the first failing constraint, typed; or run a JSONL suite of such queries (`why-not <grammar> <queries.jsonl> [--out <output.jsonl>]`).",
        hidden: false,
        positionals: &["grammar", "word|queries.jsonl"],
        flags: WHY_NOT_FLAGS,
        handler: dispatch_why_not,
    },
    CommandSpec {
        name: "serve",
        summary: "Long-lived parser: load a project once, then answer line-delimited JSON requests on stdin: ops parse, generate, inventory, match, effects, shadowedAllomorphs, health and shutdown (protocol in docs/formats/serve-protocol.md).",
        hidden: false,
        positionals: &[],
        flags: SERVE_FLAGS,
        handler: dispatch_serve,
    },
    CommandSpec {
        name: "import",
        summary: "Import a FieldWorks .fwdata project into a pg-snapshot JSON file.",
        hidden: false,
        positionals: &["project.fwdata"],
        flags: IMPORT_FLAGS,
        handler: dispatch_import,
    },
    CommandSpec {
        name: "export-hc-xml",
        summary: "Write the HermitCrab XML the C# loader reads for a pg-snapshot JSON file; refuses what the XML cannot express.",
        hidden: false,
        positionals: &["snapshot.json"],
        flags: EXPORT_HC_XML_FLAGS,
        handler: dispatch_export_hc_xml,
    },
    CommandSpec {
        name: "facts",
        summary: "Build an immutable SQLite facts artifact from a pg-snapshot JSON file.",
        hidden: false,
        positionals: &["snapshot.json"],
        flags: FACTS_FLAGS,
        handler: dispatch_facts,
    },
    #[cfg(feature = "old-fst")]
    CommandSpec {
        name: "fst-health",
        summary: "Run grammar-only FST characterization and write a HealthReport.",
        hidden: false,
        positionals: &["grammar"],
        flags: FST_HEALTH_FLAGS,
        handler: dispatch_fst_health,
    },
    #[cfg(feature = "foma-tools")]
    CommandSpec {
        name: "screen",
        summary: "Answer yes, no or undecided per wordform of a `wordform<TAB>count` list from the FST alone, never no for a wordform HermitCrab parses (docs/formats/screen.md).",
        hidden: false,
        positionals: &["grammar", "wordforms.tsv"],
        flags: SCREEN_FLAGS,
        handler: dispatch_screen,
    },
    #[cfg(feature = "old-fst")]
    CommandSpec {
        name: "fst-verify",
        summary: "Compare each word's complete FST and plain HC-Rust analysis sets.",
        hidden: false,
        positionals: &["grammar", "words"],
        flags: FST_VERIFY_FLAGS,
        handler: dispatch_fst_verify,
    },
    CommandSpec {
        name: "grammar-health",
        summary: "Run the ported hc-* HermitCrab grammar-authoring checks and print the findings.",
        hidden: false,
        positionals: &["grammar"],
        flags: GRAMMAR_HEALTH_FLAGS,
        handler: dispatch_grammar_health,
    },
    #[cfg(feature = "old-fst")]
    CommandSpec {
        name: "coverage",
        summary:
            "Report capability/conformance coverage over the registered characteristic ledger.",
        hidden: false,
        positionals: &[],
        flags: COVERAGE_FLAGS,
        handler: dispatch_coverage,
    },
    #[cfg(feature = "old-fst")]
    CommandSpec {
        name: "plan-diagram",
        summary: "Render a grammar's compiled Plan as JSON or a mermaid diagram.",
        hidden: false,
        positionals: &["grammar"],
        flags: PLAN_DIAGRAM_FLAGS,
        handler: dispatch_plan_diagram,
    },
    #[cfg(feature = "old-fst")]
    CommandSpec {
        name: "make-report",
        summary: "Compose a markdown readiness report from an already-built artifact.",
        hidden: false,
        positionals: &["grammar"],
        flags: MAKE_REPORT_FLAGS,
        handler: dispatch_make_report,
    },
    CommandSpec {
        name: "stats-cache",
        summary: "Pack statistics at rest or unpack for direct fact queries.",
        hidden: false,
        positionals: &["pack|unpack"],
        flags: STATS_CACHE_FLAGS,
        handler: dispatch_stats_cache,
    },
    CommandSpec {
        name: "stats",
        summary: "Report per-project HC/Foma engine statistics from the stats cache.",
        hidden: false,
        positionals: &["project-or-grammar"],
        flags: STATS_FLAGS,
        handler: dispatch_stats,
    },
    CommandSpec {
        name: "phonology-examples",
        summary:
            "Measure ordered phonology with a bounded, versioned JSON request under exact lexical context.",
        hidden: false,
        positionals: &["grammar", "request.json"],
        flags: PHONOLOGY_EXAMPLES_FLAGS,
        handler: dispatch_phonology_examples,
    },
    #[cfg(feature = "old-fst")]
    CommandSpec {
        name: "recipe-optimize",
        summary: "Search backend recipe candidates for a grammar under a fixed evidence budget.",
        hidden: false,
        positionals: &["grammar", "words.txt"],
        flags: RECIPE_OPTIMIZE_FLAGS,
        handler: dispatch_recipe_optimize,
    },
    #[cfg(feature = "old-fst")]
    CommandSpec {
        name: "__recipe-optimize-child",
        summary: "Internal recipe-optimize worker process; not for direct use.",
        hidden: true,
        positionals: &["grammar", "words.txt"],
        flags: RECIPE_OPTIMIZE_FLAGS,
        handler: dispatch_recipe_optimize_child,
    },
    #[cfg(feature = "old-fst")]
    CommandSpec {
        name: "__compile-worker-child",
        summary: "Internal out-of-process foma compile worker; not for direct use.",
        hidden: true,
        positionals: &[],
        flags: &[],
        handler: dispatch_compile_worker_child,
    },
];

mod help;
pub(crate) use help::{run_command_help, run_top_help, top_usage_error};

#[cfg(test)]
mod tests;
