#![allow(clippy::print_stderr, clippy::disallowed_methods)]
//! The dispatch table `main.rs::run` looks up by name, and the source `pangloss --describe` renders as JSON.

mod import_words;
mod keyboard_cost_table;
mod morpheme_stats;
mod pack_cmd;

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

/// Shared summary for `--refuse-listed-stem-guesses` on `parse`, `batch`, `serve`, `why-not`, and `screen`.
pub(crate) const REFUSE_LISTED_STEM_GUESSES_SUMMARY: &str = "refuse guessed roots matching a listed stem case-sensitively in NFD per the grammar's character table (e.g. \"Güneş\" is not refused when only \"güneş\" is listed); requires guessing on";

/// Shared summary for `--guess` on `why-not` and `screen`, matching `parse`.
pub(crate) const GUESS_SUMMARY: &str =
    "force the root guesser on, or off with =false, as `parse --guess`";

/// The shared `--out <path>` row: a command's main output, stdout when absent.
pub(crate) const fn out(summary: &'static str) -> FlagSpec {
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
fn dispatch_keyboard_cost_table(args: &[String]) -> ExitCode {
    dispatch("keyboard-cost-table", args, keyboard_cost_table::run)
}
fn dispatch_cost_compare(args: &[String]) -> ExitCode {
    dispatch("cost-compare", args, crate::cost_compare::run_cost_compare)
}
fn dispatch_translate_diff(args: &[String]) -> ExitCode {
    dispatch("translate-diff", args, crate::translate_diff_cmd::run)
}
fn dispatch_speller_bench(args: &[String]) -> ExitCode {
    dispatch(
        "speller-bench",
        args,
        crate::speller_bench_cmd::run_speller_bench_cli,
    )
}
fn dispatch_morpheme_stats(args: &[String]) -> ExitCode {
    dispatch("morpheme-stats", args, morpheme_stats::run_morpheme_stats)
}
fn dispatch_readings_histogram(args: &[String]) -> ExitCode {
    dispatch(
        "readings-histogram",
        args,
        crate::readings_histogram::run_readings_histogram,
    )
}
fn dispatch_generate(args: &[String]) -> ExitCode {
    dispatch("generate", args, crate::run_generate)
}
fn dispatch_why_not(args: &[String]) -> ExitCode {
    dispatch("why-not", args, crate::why_not_cmd::run_why_not)
}
fn dispatch_parse(args: &[String]) -> ExitCode {
    dispatch("parse", args, crate::parse_cmd::run_parse)
}
fn dispatch_serve(args: &[String]) -> ExitCode {
    crate::serve::run_serve(args)
}
fn dispatch_import(args: &[String]) -> ExitCode {
    dispatch("import", args, crate::run_import)
}
fn dispatch_pack(args: &[String]) -> ExitCode {
    dispatch("pack", args, pack_cmd::run_pack)
}
fn dispatch_export_spelling_marks(args: &[String]) -> ExitCode {
    dispatch(
        "export-spelling-marks",
        args,
        crate::serve::spelling_marks::export,
    )
}

fn dispatch_import_fieldworks_words(args: &[String]) -> ExitCode {
    dispatch(
        "import-fieldworks-words",
        args,
        import_words::run_import_words,
    )
}

fn dispatch_export_fwmd(args: &[String]) -> ExitCode {
    crate::export_fwmd_cmd::run_export_fwmd(args)
}
fn dispatch_export_hc_xml(args: &[String]) -> ExitCode {
    crate::export_hc_xml_cmd::run_export_hc_xml(args)
}
fn dispatch_facts(args: &[String]) -> ExitCode {
    crate::facts_cmd::run_facts(args)
}
fn dispatch_screen(args: &[String]) -> ExitCode {
    dispatch("screen", args, crate::screen_cmd::run_screen)
}
fn dispatch_find(args: &[String]) -> ExitCode {
    dispatch("find", args, crate::find_cmd::run_find)
}
fn dispatch_grammar_health(args: &[String]) -> ExitCode {
    dispatch(
        "grammar-health",
        args,
        crate::grammar_health::run_grammar_health,
    )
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
fn dispatch_rule_diagnostics(args: &[String]) -> ExitCode {
    dispatch(
        "rule-diagnostics",
        args,
        crate::rule_diagnostics_cmd::run_rule_diagnostics,
    )
}
fn dispatch_phonology_examples(args: &[String]) -> ExitCode {
    dispatch(
        "phonology-examples",
        args,
        crate::phonology_examples::run_phonology_examples,
    )
}

/// Writes a single non-fatal status notice to stderr without adding a new allow-list entry.
pub(crate) fn notice(message: &str) {
    eprintln!("{message}");
}

/// Prints `COMMANDS` as JSON, hidden rows marked `"hidden": true` rather than omitted.
pub(crate) fn run_describe(args: &[String]) -> ExitCode {
    if let Some(extra) = args.first() {
        return top_usage_error_for(
            "--describe",
            &format!("--describe takes no arguments, got `{extra}`"),
            args,
        );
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
        summary: "write FieldWorks ParseAnalysis JSONL rows to this sidecar path, each before its TSV row (with --stats the rows and lines are written after the last word); refused with --start above 0; a grammar loaded from a project or snapshot also gets one GRAMMARDIGEST<tab><json> line on stderr (the members of import --digest); none with --without, a diagnostic run, an HC XML grammar or a --result-cache run that parses nothing",
    },
    FlagSpec {
        name: "--morph-spans",
        takes_value: false,
        summary: "add per-morph surface spans (morphSpans) to each --analyses reading; requires --analyses; combines with --stats",
    },
    FlagSpec {
        name: "--rules-fired",
        takes_value: false,
        summary: "add the rules each --analyses reading's derivation applied (rulesFired), in firing order with the template slot each affix filled; requires --analyses; combines with --stats",
    },
    FlagSpec {
        name: "--morph-occurrences",
        takes_value: false,
        summary: "add surface-ordered morphOccurrences (preserving repeated affixes and compound members with optional application and subsumed) to each --analyses reading; requires --analyses; combines with --stats, --morph-spans, --rules-fired, --query-fields and --analysis-facts",
    },
    FlagSpec {
        name: "--rank-readings",
        takes_value: false,
        summary: "list each word's --analyses readings by word-shape probability, best first, and add shapeScore to each scored reading; reads the TRNG counts of a .pgpack grammar, or --training-counts; refused without either; requires --analyses (unreleased, #2139)",
    },
    FlagSpec {
        name: "--training-counts",
        takes_value: true,
        summary: "pangloss.morpheme-stats/2 counts (from `pangloss morpheme-stats`) to score readings with; implies --rank-readings; requires --analyses; the grammar must be the one the counts were made from (unreleased, #2139)",
    },
    FlagSpec {
        name: "--retire",
        takes_value: true,
        summary: "entry or allomorph guids (repeatable or comma-separated): what-if-retire; parse with them deleted in memory and write one pangloss.retire row per word to --retire-out; needs a .fwdata, .fwbackup or snapshot .json grammar",
    },
    FlagSpec {
        name: "--retire-out",
        takes_value: true,
        summary: "the pangloss.retire JSONL report path for --retire; no batch TSV is written",
    },
    FlagSpec {
        name: "--without",
        takes_value: true,
        summary: "guids (repeatable or comma-separated) of lexical entries, allomorphs, phonological rules, compound rules, affix templates or ad hoc co-occurrence rules to leave out: parse as if they were deleted from the grammar; a template slot or any other object, or an unknown guid, is an error naming its kind; needs a .fwdata, .fwbackup or snapshot .json grammar",
    },
    FlagSpec {
        name: "--query-fields",
        takes_value: false,
        summary: "add readingCount, a typed failure, and per-morph entry and signature (plus a reading signature) to each --analyses row; requires --analyses",
    },
    FlagSpec {
        name: "--analysis-facts",
        takes_value: false,
        summary: "add a facts member to each --analyses reading: the word's part of speech and features after derivation, each root's class id, listed by inventory stemClasses or rootClasses (null with a reason when it has none); combines with --query-fields; requires --analyses, refuses --partials and a diagnostic run",
    },
    FlagSpec {
        name: "--name",
        takes_value: false,
        summary: "treat an unparsed word as a proper name and return its surface form unchanged (requires --translate)",
    },
    FlagSpec {
        name: "--include-wfi-glosses",
        takes_value: false,
        summary: "include opted-in human-approved FieldWorks WfiGloss entries ahead of entry/composed/literal readings (requires --translate)",
    },
    FlagSpec {
        name: "--translate",
        takes_value: true,
        summary: "[=explain|ir]; add a translation member to each --analyses row with the word's meaning in English, optional per-piece explain provenance, or native-only SemOp IR JSON; requires --analyses, refuses a diagnostic run",
    },
    FlagSpec {
        name: "--lexicon",
        takes_value: true,
        summary: "a LexiconDocument JSON file (the one serve's `lexicon` op reads): parse with its active added roots as well as the grammar's, so a supplied root takes affixes and its morph carries suppliedEntry (its `pgl_` entry id) and null form/msa; refused with --result-cache, --cache, --stats, --engine, --retire, --without, --screen-first and a diagnostic run; absent, the output is byte for byte what it was",
    },
    FlagSpec {
        name: "--result-cache",
        takes_value: true,
        summary: "<dir>|auto: replay rows of an unchanged grammar, options and word from a size-capped cache; requires --analyses, refuses --stats, --cache, --partials, --start, --engine, --cost-column and --trace-*; refuses an <out.tsv> or --analyses path that is the grammar or word list; keyed by the grammar bytes and the running executable's bytes",
    },
    FlagSpec {
        name: "--max-words",
        takes_value: true,
        summary: "N|all (default 1000, or all with --screen-first check, --trace-*, --stats, --cache, --stats-manifest, --retire, --result-cache, --cost-column or --work-columns): parse at most N words, in file order; a word --screen-first skip rejects does not count. Every later word gets status NOTPARSED, and stderr ends with a MAXWORDS line. N is refused with --screen-first check, --trace-*, --stats, --cache, --stats-manifest, --retire, --result-cache, --cost-column and --work-columns",
    },
    FlagSpec {
        name: "--screen-first",
        takes_value: true,
        summary: "skip|check: screen each word before parsing it. For a list of 800 words or more the screen has the template stage, when the grammar's templates call for it, and rejects more words; else it is the plain screen (the SCREENFIRST line names which and why). skip parses only words the screen does not reject and writes status SCREENED for the others; check parses every word and fails when a rejected word has an analysis. Refused with --partials, --guess, --trace-*, --stats, --cache, --stats-manifest, --retire, --result-cache, --cost-column and --remove-redundant-deletion-unapplications=false",
    },
    FlagSpec {
        name: "--cache-dir",
        takes_value: true,
        summary: "with --screen-first, cache compiled cascade layers in this directory across runs (default: none); refused with --without",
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
        name: "--refuse-listed-stem-guesses",
        takes_value: false,
        summary: REFUSE_LISTED_STEM_GUESSES_SUMMARY,
    },
    FlagSpec {
        name: "--remove-redundant-deletion-unapplications",
        takes_value: true,
        summary: "Machine's RemoveRedundantDeletionUnapplications, on by default: a rule that deletes one segment, with one subrule, skips the analysis re-insertions another position already builds; =false restores the unpruned search, which also finds a deletion stacked twice only because an unrelated rule's optional node adds a position (docs/formats/hc-mechanics.md); =false is refused with --stats and the flag is refused with --engine=fst",
    },
    FlagSpec {
        name: "--partials",
        takes_value: true,
        summary: "append up to K same-pass rejection summaries as JSON (K=1..3)",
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
    FlagSpec {
        name: "--morpher-settings",
        takes_value: true,
        summary: "a morpher.json settings file (PROTOCOL.md section 8: DelReapps, MaxRoots, MergeAnalyses, MakePartialsFinal, GuessRoots); unknown keys and unsupported MaxAlternatives/MergeMSAs are errors; refused with --guess, --always-enforce-final-templates, --stats, --cache, --stats-manifest, --result-cache, --retire, --without, --screen-first and a diagnostic run",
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
        name: "--guess",
        takes_value: true,
        summary: GUESS_SUMMARY,
    },
    FlagSpec {
        name: "--refuse-listed-stem-guesses",
        takes_value: false,
        summary: REFUSE_LISTED_STEM_GUESSES_SUMMARY,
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
    FlagSpec {
        name: "--lexicon",
        takes_value: true,
        summary: "with --requests: a LexiconDocument JSON file (the one serve's `lexicon` op reads), so request.root.entryGuid may name an active supplied `pgl_` root",
    },
    crate::diagnostics_out::FLAG,
];

const SERVE_FLAGS: &[FlagSpec] = &[
    FlagSpec {
        name: "--spelling-marks",
        takes_value: true,
        summary: "<language>=<path>: a pangloss-spelling-marks/v1 document (from export-spelling-marks) whose correct and incorrect wordforms decide check and suggest for that language, whatever its source, a grammar or a dictionary; repeatable. A language with no spelling source, or two documents for one language (a FieldWorks project's own marks count as one), refuses the start (bad_request naming the language)",
    },
    FlagSpec {
        name: "--dictionary",
        takes_value: true,
        summary: "<language>=<prefix>: a Hunspell Dictionary pack (<prefix>.aff, .dic and .pgdict.json) the session checks that language with; repeatable. A language has one spelling source: a second pack for it, or one for the grammar's language, refuses the start (bad_request naming the language)",
    },
    FlagSpec { name: "--word-mem-cap-mib", takes_value: true, summary: "counted MiB of retained per-word parser state (default 100; 0 unbounded)" },
    FlagSpec {
        name: "--project",
        takes_value: true,
        summary: "the .fwdata project, pg-snapshot .json, .pgpack, or HC XML to load as primary grammar (required unless --grammar is given)",
    },
    FlagSpec {
        name: "--grammar",
        takes_value: true,
        summary: "[<language>=]<path>: load a grammar (.fwdata, pg-snapshot .json, .pgpack, or HC XML); repeatable. An explicit <language>= overrides the grammar's bound vernacular tags and is required for HC XML when more than one grammar is loaded",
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
        name: "--refuse-listed-stem-guesses",
        takes_value: false,
        summary: REFUSE_LISTED_STEM_GUESSES_SUMMARY,
    },
    FlagSpec {
        name: "--include-wfi-glosses",
        takes_value: false,
        summary: "include opted-in human-approved FieldWorks WfiGloss entries when loading non-pack grammars",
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
    FlagSpec {
        name: "--document-stats-max-bytes",
        takes_value: true,
        summary: "counted byte cap across all live documentStats documents (default 8388608; 0 disables live document counting)",
    },
    FlagSpec {
        name: "--document-stats-max-docs",
        takes_value: true,
        summary: "maximum concurrently open live documentStats documents (default 8; 0 disables live document counting)",
    },
    FlagSpec {
        name: "--resource-profile",
        takes_value: true,
        summary: "resource preset (low-memory, balanced, throughput; default balanced); explicit cap flags override it",
    },
    FlagSpec {
        name: "--text-policy",
        takes_value: true,
        summary: "path to a pangloss-text-policy/v1 TOML document (<= 256 KiB) loaded as Layer 3 workspace override",
    },
];

const PARSE_FLAGS: &[FlagSpec] = &[
    FlagSpec {
        name: "--without",
        takes_value: true,
        summary: "guids (repeatable or comma-separated) of lexical entries, allomorphs, phonological rules, compound rules, affix templates or ad hoc co-occurrence rules to leave out: parse as if they were deleted from the grammar; a template slot or any other object, or an unknown guid, is an error naming its kind; needs a .fwdata, .fwbackup or snapshot .json grammar",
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
        name: "--morph-occurrences",
        takes_value: false,
        summary: "add surface-ordered morphOccurrences to each analysis in --trace-details output (requires --trace-details)",
    },
    FlagSpec {
        name: "--rank-readings",
        takes_value: false,
        summary: "print a reading: line per reading (shapeScore, or - when it has none, then its gloss), best first by word-shape probability, and order --gloss lines the same way; reads the TRNG counts of a .pgpack grammar, or --training-counts; refused without either (unreleased, #2139)",
    },
    FlagSpec {
        name: "--training-counts",
        takes_value: true,
        summary: "pangloss.morpheme-stats/2 counts (from `pangloss morpheme-stats`) to rank readings with; implies --rank-readings; the grammar must be the one the counts were made from (unreleased, #2139)",
    },
    FlagSpec {
        name: "--name",
        takes_value: false,
        summary: "treat an unparsed word as a proper name and return its surface form unchanged",
    },
    FlagSpec {
        name: "--translate",
        takes_value: true,
        summary: "[=explain|ir]; print a translation: line per reading of the word's meaning in English, optional per-piece explain provenance, or native-only SemOp IR JSON",
    },
    FlagSpec {
        name: "--include-wfi-glosses",
        takes_value: false,
        summary: "include opted-in human-approved FieldWorks WfiGloss entries ahead of entry/composed/literal readings (requires --translate)",
    },
    FlagSpec {
        name: "--gloss",
        takes_value: false,
        summary: "print a Leipzig gloss line per analysis",
    },
    FlagSpec {
        name: "--guess",
        takes_value: true,
        summary: "retry an out-of-lexicon empty analysis via the lexical-pattern guesser; =false turns it off; overrides the project's <HC><GuessRoots> (default true), which applies when the flag is absent",
    },
    FlagSpec {
        name: "--refuse-listed-stem-guesses",
        takes_value: false,
        summary: REFUSE_LISTED_STEM_GUESSES_SUMMARY,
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
    FlagSpec {
        name: "--digest",
        takes_value: false,
        summary: "write no snapshot; print one JSON line on stdout with grammarDigest, grammarDigestSemantics and complete; also reads a snapshot .json; refuses --out, --no-provenance, --compact and --full-provenance",
    },
    FlagSpec {
        name: "--no-provenance",
        takes_value: false,
        summary: "emit compact JSON with a minimal schemaVersion 1 conversionProvenance stub (compiles and keeps grammarDigest/complete, but cannot produce facts); refuses --digest and --full-provenance",
    },
    FlagSpec {
        name: "--compact",
        takes_value: false,
        summary: "emit compact single-line JSON without pretty-print indentation; refuses --digest",
    },
    FlagSpec {
        name: "--full-provenance",
        takes_value: false,
        summary: "explicitly emit full schemaVersion 2 conversionProvenance (currently the default); refuses --digest and --no-provenance",
    },
    crate::diagnostics_out::FLAG,
];

const PHONOLOGY_EXAMPLES_FLAGS: &[FlagSpec] = &[
    crate::cli_error::FAILURE_JSON_FLAG,
    out("write the result JSON to this path (default stdout)"),
    crate::diagnostics_out::FLAG,
];

const EXPORT_FWMD_FLAGS: &[FlagSpec] = &[
    FlagSpec {
        name: "--kind",
        takes_value: true,
        summary: "export kind: texts, guide, issues, links, or project (default texts)",
    },
    FlagSpec {
        name: "--text",
        takes_value: true,
        summary: "FieldWorks Text GUID to export (repeatable; default exports every text; --kind texts only)",
    },
    FlagSpec {
        name: "--parse-missing",
        takes_value: false,
        summary: "parse unanalyzed words with the loaded grammar and mark them \\ap parser (--kind texts only)",
    },
    out("write exported documents to a directory or a single matching file; --kind project requires a directory"),
    FlagSpec {
        name: "--json",
        takes_value: false,
        summary: "write one pangloss.export-fwmd result object to stdout",
    },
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

const EXPORT_SPELLING_MARKS_FLAGS: &[FlagSpec] = &[
    FlagSpec {
        name: "--out",
        takes_value: true,
        summary: "the new file to write the pangloss-spelling-marks/v1 document to (required); an existing file is never replaced",
    },
    FlagSpec {
        name: "--language",
        takes_value: true,
        summary: "the language tag the marks bind to (default: the project's default vernacular writing system)",
    },
    crate::cli_error::FAILURE_JSON_FLAG,
];

const IMPORT_FIELDWORKS_WORDS_FLAGS: &[FlagSpec] = &[
    FlagSpec {
        name: "--language",
        takes_value: true,
        summary: "the language tag the word lists bind to, and the language whose dictionary --dir looks for (required)",
    },
    FlagSpec {
        name: "--dic",
        takes_value: true,
        summary: "the FieldWorks added-word .dic file to read; not with --dir",
    },
    FlagSpec {
        name: "--dir",
        takes_value: true,
        summary: "the folder of FieldWorks .dic files (fil_Latn_PH.dic): the file whose tag equals --language, else the nearest shorter tag (never shorter than the name after x for private-use, mis, mul, or und tags). Without --dic and --dir, Windows reads %APPDATA%\\hunspell",
    },
    FlagSpec {
        name: "--out",
        takes_value: true,
        summary: "the new file to write the pangloss-word-lists/v2 document to (required); an existing file is refused unless --force is passed",
    },
    FlagSpec {
        name: "--force",
        takes_value: false,
        summary: "overwrite --out if it already exists",
    },
    FlagSpec {
        name: "--json",
        takes_value: false,
        summary: "write one pangloss.import-fieldworks-words result object to stdout (the words written, the entries left out with their line numbers); a failure is one pangloss.error document",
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

const GRAMMAR_HEALTH_FLAGS: &[FlagSpec] = &[
    crate::cli_error::FAILURE_JSON_FLAG,
    out("write the health JSON to this path (default stdout)"),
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

const MORPHEME_STATS_FLAGS: &[FlagSpec] = &[
    crate::cli_error::FAILURE_JSON_FLAG,
    FlagSpec {
        name: "--out",
        takes_value: true,
        summary: "write the document here instead of stdout",
    },
    FlagSpec {
        name: "--threads",
        takes_value: true,
        summary: "parse threads (default: the CPUs, at most 8); the document is the same bytes at any count",
    },
    FlagSpec {
        name: "--work-cap",
        takes_value: true,
        summary: "N or \"unbounded\"; the work steps one word may spend (default: 5000000000); a word it stops is counted as incomplete",
    },
    FlagSpec {
        name: "--word-mem-cap-mib",
        takes_value: true,
        summary: "counted MiB of retained per-word parser state (default 100; 0 unbounded)",
    },
    FlagSpec {
        name: "--word-timeout-ms",
        takes_value: true,
        summary: "wall-clock deadline per word; a word it stops is counted as incomplete, and the counts then depend on the machine",
    },
    FlagSpec {
        name: "--weighting",
        takes_value: true,
        summary: "uniform (default) or em: how an ambiguous word's count divides over its readings; em gives each reading a share in proportion to its probability under the counts so far, so a far-fetched split stops counting as much as a common word (#2150)",
    },
    FlagSpec {
        name: "--em-rounds",
        takes_value: true,
        summary: "with --weighting em, the most re-division rounds (1..=100, default 10; stops sooner once the counts settle); the schema is unchanged but the counts of separate texts no longer add to those of the texts together",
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

const RULE_DIAGNOSTICS_FLAGS: &[FlagSpec] = &[crate::cli_error::FAILURE_JSON_FLAG];

const COST_COMPARE_FLAGS: &[FlagSpec] = &[FlagSpec {
    name: "--json",
    takes_value: false,
    summary: "print the comparison as one JSON object",
}];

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
        name: "keyboard-cost-table",
        summary: "Write the pangloss.costTable/1 of a keyboard layout (a CLDR layout id, a language's default layout, or US QWERTY) for suggest's costTable; the same table as the serve op keyboardCostTable.",
        hidden: false,
        positionals: &[],
        flags: keyboard_cost_table::FLAGS,
        handler: dispatch_keyboard_cost_table,
    },
    CommandSpec {
        name: "speller-bench",
        summary: "Run deterministic coverage, false-accept, seeded suggest, and Unicode fuzz benchmarks against a grammar and optional Hunspell dictionary, emitting pangloss.spellerBench/1 JSON.",
        hidden: false,
        positionals: &[],
        flags: crate::speller_bench_cmd::FLAGS,
        handler: dispatch_speller_bench,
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
        name: "translate-diff",
        summary: "Compare word translations between two grammars or packs over a word list and report changed, gained, and lost words.",
        hidden: false,
        positionals: &["before", "after", "words.txt"],
        flags: crate::translate_diff_cmd::FLAGS,
        handler: dispatch_translate_diff,
    },
    CommandSpec {
        name: "morpheme-stats",
        summary: "Count how often each morpheme, part of speech, inflection class, stem class, affix slot and exception feature of a grammar occurs in text files, as `pangloss.morpheme-stats`.",
        hidden: false,
        positionals: &["grammar", "text-file..."],
        flags: MORPHEME_STATS_FLAGS,
        handler: dispatch_morpheme_stats,
    },
    CommandSpec {
        name: "readings-histogram",
        summary: "Count the words of a `batch` TSV by how many Readings each has (0, 1, 2, ...); words that did not finish ok are counted apart.",
        hidden: false,
        positionals: &["batch.tsv"],
        flags: READINGS_HISTOGRAM_FLAGS,
        handler: dispatch_readings_histogram,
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
        summary: "Explain why a word is not parsed along given morph candidates: the first failing constraint, typed; or run a JSONL suite of such queries (`why-not <grammar> <queries.jsonl> [<output.jsonl> | --out <output.jsonl>]`).",
        hidden: false,
        positionals: &["grammar", "word|queries.jsonl", "output.jsonl?"],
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
        name: "pack",
        summary: "Build a .pgpack container v2 language pack from a grammar or FieldWorks project.",
        hidden: false,
        positionals: &["grammar"],
        flags: pack_cmd::PACK_FLAGS,
        handler: dispatch_pack,
    },
    CommandSpec {
        name: "export-fwmd",
        summary: "Export FieldWorks interlinear texts, Grammar Guide sections, open issues, and link lists from a .fwdata or .fwbackup project as deterministic .fw.md files.",
        hidden: false,
        positionals: &["project.fwdata"],
        flags: EXPORT_FWMD_FLAGS,
        handler: dispatch_export_fwmd,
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
        name: "export-spelling-marks",
        summary: "Write a FieldWorks project's correct and incorrect wordforms as a pangloss-spelling-marks/v1 document that serve --spelling-marks and the C ABI read.",
        hidden: false,
        positionals: &["project.fwdata"],
        flags: EXPORT_SPELLING_MARKS_FLAGS,
        handler: dispatch_export_spelling_marks,
    },
    CommandSpec {
        name: "import-fieldworks-words",
        summary: "Write a FieldWorks added-word .dic as the accepted words of a pangloss-word-lists/v2 document.",
        hidden: false,
        positionals: &[],
        flags: IMPORT_FIELDWORKS_WORDS_FLAGS,
        handler: dispatch_import_fieldworks_words,
    },
    CommandSpec {
        name: "facts",
        summary: "Build an immutable SQLite facts artifact from a pg-snapshot JSON file.",
        hidden: false,
        positionals: &["snapshot.json"],
        flags: FACTS_FLAGS,
        handler: dispatch_facts,
    },
    CommandSpec {
        name: "screen",
        summary: "Answer yes, no or undecided per wordform of a `wordform<TAB>count` list from the FST alone, never no for a wordform HermitCrab parses (docs/formats/screen.md).",
        hidden: false,
        positionals: &["grammar", "wordforms.tsv"],
        flags: crate::screen_cmd::SCREEN_FLAGS,
        handler: dispatch_screen,
    },
    CommandSpec {
        name: "find",
        summary: "Find occurrences of grammar queries or wordforms in text with surrounding context and optional parse confirmation.",
        hidden: false,
        positionals: &["grammar"],
        flags: crate::find_cmd::FIND_FLAGS,
        handler: dispatch_find,
    },
    CommandSpec {
        name: "grammar-health",
        summary: "Run the ported hc-* HermitCrab grammar-authoring checks and print the findings.",
        hidden: false,
        positionals: &["grammar"],
        flags: GRAMMAR_HEALTH_FLAGS,
        handler: dispatch_grammar_health,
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
        name: "rule-diagnostics",
        summary: "Write a 4-column TSV (`rule`, `severity`, `shape`, `message`) of declined rule shapes in a grammar (conformance PROTOCOL.md section 15).",
        hidden: false,
        positionals: &["grammar", "output.tsv"],
        flags: RULE_DIAGNOSTICS_FLAGS,
        handler: dispatch_rule_diagnostics,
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
];

mod describe;
use describe::{command_out, describe_doc, CommandOut, FlagOut};
mod help;
pub(crate) use help::{run_command_help, run_top_help, top_usage_error, top_usage_error_for};

#[cfg(test)]
mod tests;
