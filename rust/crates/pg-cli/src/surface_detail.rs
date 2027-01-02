//! The value type, default, level, output schema and exit codes `pangloss --describe` declares beyond a flag or command name.

use crate::formats::{self as f, Format};
use serde::Serialize;

/// How settled a flag, command or env var is, as in `docs/formats/INTERFACES.md`.
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Level {
    /// May change without coordinating with Motif.
    Experimental,
    /// Changes only additively, or with a version bump coordinated with Motif.
    Stable,
    /// Never grows.
    Frozen,
}

/// Whether the flag's value is given, may be given, or is never given.
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ValueForm {
    Required,
    /// Bare, or `--flag=value`; a following word is never taken as the value.
    Optional,
    None,
}

/// The detail of one flag; absent fields are omitted from the document.
#[derive(Clone, Copy)]
pub(crate) struct FlagDetail {
    pub(crate) value_type: Option<&'static str>,
    pub(crate) values: &'static [&'static str],
    pub(crate) default: Option<&'static str>,
    pub(crate) value_form: ValueForm,
    pub(crate) repeatable: bool,
    pub(crate) level: Option<Level>,
    pub(crate) output_schema: Option<&'static str>,
}

const NONE: FlagDetail = FlagDetail {
    value_type: None,
    values: &[],
    default: None,
    value_form: ValueForm::None,
    repeatable: false,
    level: None,
    output_schema: None,
};

const fn typed(value_type: &'static str) -> FlagDetail {
    FlagDetail {
        value_type: Some(value_type),
        value_form: ValueForm::Required,
        ..NONE
    }
}

const fn with_default(d: FlagDetail, default: &'static str) -> FlagDetail {
    FlagDetail {
        default: Some(default),
        ..d
    }
}

const fn optional(d: FlagDetail) -> FlagDetail {
    FlagDetail {
        value_form: ValueForm::Optional,
        ..d
    }
}

const fn repeated(d: FlagDetail) -> FlagDetail {
    FlagDetail {
        repeatable: true,
        ..d
    }
}

const fn choice(values: &'static [&'static str]) -> FlagDetail {
    FlagDetail {
        value_type: Some("enum"),
        values,
        value_form: ValueForm::Required,
        ..NONE
    }
}

const fn at(d: FlagDetail, level: Level) -> FlagDetail {
    FlagDetail {
        level: Some(level),
        ..d
    }
}

const fn with_schema(d: FlagDetail, format: Format) -> FlagDetail {
    FlagDetail {
        output_schema: Some(format.schema),
        ..d
    }
}

const PATH: FlagDetail = typed("path");
const INT: FlagDetail = typed("integer");
const INT_OR_UNBOUNDED: FlagDetail = typed("integerOrUnbounded");
const TEXT: FlagDetail = typed("string");
const GUIDS: FlagDetail = typed("guidList");
const BOOL: FlagDetail = optional(typed("boolean"));

/// The detail for `flag` of `command`, or `None` when this table does not know the flag. A per-command entry wins over the by-name entry.
pub(crate) fn flag_detail(command: &str, flag: &str) -> Option<FlagDetail> {
    if let Some(d) = by_command(command, flag) {
        return Some(d);
    }
    by_name(flag)
}

fn by_command(command: &str, flag: &str) -> Option<FlagDetail> {
    let d = match (command, flag) {
        ("batch" | "serve" | "parse" | "analyze-text" | "translate-diff", "--word-mem-cap-mib") => {
            with_default(INT_OR_UNBOUNDED, "100")
        }
        ("batch" | "serve" | "parse" | "analyze-text" | "translate-diff", "--work-cap") => {
            with_default(INT_OR_UNBOUNDED, "5000000000")
        }
        ("batch", "--stats") => NONE,
        ("parse" | "batch", "--training-counts") => at(PATH, Level::Experimental),
        ("parse" | "batch" | "translate-diff", "--name") => at(NONE, Level::Experimental),
        ("parse" | "batch" | "translate-diff", "--translate") => {
            at(optional(choice(&["explain", "ir"])), Level::Experimental)
        }
        ("parse" | "batch" | "pack" | "serve" | "translate-diff", "--include-wfi-glosses") => {
            at(NONE, Level::Experimental)
        }
        ("batch", "--max-words") => at(with_default(TEXT, "1000"), Level::Experimental),
        ("batch", "--screen-first") => at(choice(&["skip", "check"]), Level::Experimental),
        ("batch", "--stats-profile") => with_default(choice(&["full", "word-only"]), "full"),
        ("batch", "--capture-cap-mib") => with_default(INT_OR_UNBOUNDED, "256"),
        ("analyze-text", "--pack") => repeated(TEXT),
        ("pack", "--out") => at(by_name(flag)?, Level::Experimental),
        (
            "pack",
            "--tier0" | "--training-counts" | "--word-counts" | "--attach-mlm" | "--attach-mlv"
            | "--attach-weights" | "--sign-key",
        ) => at(PATH, Level::Experimental),
        ("pack", "--no-screen" | "--compress" | "--strip-weights") => at(NONE, Level::Experimental),
        ("pack", "--license-class") => at(choice(&["open", "commercial"]), Level::Experimental),
        ("pack", "--license-spdx" | "--key-id" | "--corpus-name" | "--corpus-rights") => {
            at(TEXT, Level::Experimental)
        }
        ("pack", "--template-stage" | "--json" | "--text-policy" | "--diagnostics-out") => {
            at(by_name(flag)?, Level::Experimental)
        }
        ("serve", "--grammar") => at(repeated(PATH), Level::Experimental),
        ("export-spelling-marks" | "import-fieldworks-words", "--language") => TEXT,
        ("import-fieldworks-words", "--dic" | "--dir") => TEXT,
        ("import-fieldworks-words", "--force") => NONE,
        ("keyboard-cost-table", "--layout" | "--language" | "--kmx-id" | "--kmx-version") => TEXT,
        ("keyboard-cost-table", "--kmx" | "--kmx-report") => PATH,
        ("keyboard-cost-table", "--out") => with_schema(by_name(flag)?, f::COST_TABLE),
        (
            "speller-bench",
            "--grammar" | "--corpus" | "--never-forms" | "--dictionary" | "--contextual"
            | "--dump-cases" | "--dump-features" | "--suggest-weights",
        ) => PATH,
        (
            "speller-bench",
            "--lm-units-per-nat"
            | "--lm-affix-weight"
            | "--lm-bayes-lift-alpha"
            | "--lm-entropy-gate"
            | "--lm-temperature",
        ) => typed("number"),
        ("speller-bench", "--added-word-stress") => NONE,
        ("speller-bench", "--output") => with_schema(PATH, f::SPELLER_BENCH),
        (
            "speller-bench",
            "--lang"
            | "--corpus-id"
            | "--corpus-name"
            | "--corpus-licence"
            | "--corpus-url"
            | "--incumbent-licence",
        ) => TEXT,
        ("speller-bench", "--corpus-relation") => {
            with_default(choice(&["independent", "built", "consulted"]), "consulted")
        }
        ("speller-bench", "--seed") => with_default(INT, "42"),
        ("speller-bench", "--max-candidates") => with_default(INT, "20000"),
        ("speller-bench", "--sample-size") => with_default(INT, "200"),
        ("speller-bench", "--suggest-budget-ms") => with_default(INT, "0"),
        ("speller-bench", "--max-edits") => with_default(INT, "2"),
        ("speller-bench", "--top-k") => with_default(INT, "5"),
        ("batch", "--out") => with_schema(by_name(flag)?, f::BATCH_TSV),
        ("batch", "--stats-manifest") => with_schema(by_name(flag)?, f::STATS_MANIFEST),
        ("why-not", "--out") => with_schema(by_name(flag)?, f::WHY_NOT_ROWS),
        ("why-not", "--json") => with_schema(by_name(flag)?, f::WHY_NOT),
        ("parse", "--json") => with_schema(by_name(flag)?, f::TRACE),
        ("generate", "--out" | "--trace-all") => at(
            with_schema(by_name(flag)?, f::GENERATE_ROWS),
            Level::Experimental,
        ),
        ("generate", "--append" | "--max-rows" | "--start-line") => {
            at(by_name(flag)?, Level::Experimental)
        }
        ("import", "--out") => with_schema(by_name(flag)?, f::SNAPSHOT),
        ("import", "--digest" | "--no-provenance" | "--compact" | "--full-provenance") => {
            at(by_name(flag)?, Level::Experimental)
        }
        ("phonology-examples", "--out") => with_schema(by_name(flag)?, f::PHONOLOGY_EXAMPLES),
        ("export-fwmd", "--kind") => with_default(
            choice(&["texts", "guide", "issues", "links", "project"]),
            "texts",
        ),
        ("export-fwmd", "--text") => repeated(TEXT),
        ("export-fwmd", "--parse-missing") => NONE,
        ("export-fwmd", "--json") => with_schema(by_name(flag)?, f::EXPORT_FWMD),
        ("export-hc-xml", "--json") => with_schema(by_name(flag)?, f::EXPORT_HC_XML),
        ("export-spelling-marks", "--out") => with_schema(by_name(flag)?, f::SPELLING_MARKS),
        ("import-fieldworks-words", "--out") => with_schema(by_name(flag)?, f::WORD_LISTS),
        ("import-fieldworks-words", "--json") => {
            with_schema(by_name(flag)?, f::IMPORT_WORDS_RESULT)
        }
        ("facts", "--out") => with_schema(by_name(flag)?, f::FACTS),
        ("facts", "--json") => with_schema(by_name(flag)?, f::FACTS_RESULT),
        ("grammar-health", "--out") => with_schema(by_name(flag)?, f::GRAMMAR_HEALTH),
        ("stats", "--json") => with_schema(by_name(flag)?, f::STATS_ROWS),
        ("morpheme-stats", "--out") => with_schema(by_name(flag)?, f::MORPHEME_STATS),
        ("morpheme-stats", "--weighting") => with_default(choice(&["uniform", "em"]), "uniform"),
        ("morpheme-stats", "--em-rounds") => with_default(INT, "10"),
        ("readings-histogram", "--json") => with_schema(by_name(flag)?, f::READINGS_HISTOGRAM),
        ("cost-compare", "--json") => with_schema(by_name(flag)?, f::COST_COMPARE),
        ("translate-diff", "--json") => with_schema(by_name(flag)?, f::TRANSLATE_DIFF),
        ("screen", "--out") => with_schema(by_name(flag)?, f::SCREEN_ROWS),
        ("screen", "--summary-out") => with_schema(by_name(flag)?, f::SCREEN),
        ("find", "--text") => TEXT,
        ("find", "--file" | "--queries-file") => PATH,
        ("find", "--query" | "--wordform") => repeated(TEXT),
        ("find", "--context-unit") => with_default(choice(&["words", "sentence"]), "words"),
        ("find", "--before" | "--after" | "--max-per-wordform" | "--limit") => INT,
        ("find", "--case-policy") => with_default(
            choice(&["written-then-lower", "exact"]),
            "written-then-lower",
        ),
        ("find", "--hyphens") => with_default(choice(&["end", "join"]), "end"),
        ("find", "--no-confirm" | "--no-screen") => NONE,
        ("find", "--out") => PATH,
        ("find", "--json") => with_schema(NONE, f::FIND_ROWS),
        _ => return None,
    };
    Some(d)
}

fn by_name(flag: &str) -> Option<FlagDetail> {
    use Level::{Experimental, Frozen};
    let d = match flag {
        // Paths
        "--out" | "--summary-out" | "--cache" | "--cache-dir" | "--context" | "--stats"
        | "--facts-context" | "--profile" | "--grammar" | "--pack" | "--request" | "--attested"
        | "--query" | "--project" => PATH,
        "--analyses" => with_schema(PATH, f::PARSE_ANALYSIS),
        "--retire-out" => with_schema(PATH, f::RETIRE),
        "--stats-manifest" => PATH,
        "--snapshot-out" => with_schema(PATH, f::SNAPSHOT),
        "--facts-out" => with_schema(PATH, f::FACTS),
        "--requests" => with_schema(PATH, f::GENERATE_ROWS),
        "--trace-rejections" => with_schema(PATH, f::DIAGNOSTIC),
        "--diagnostics-out" => at(with_schema(PATH, f::DIAGNOSTICS), Experimental),
        "--expect-json" => repeated(PATH),
        "--result-cache" => TEXT,
        // Integers
        "--threads"
        | "--start"
        | "--start-line"
        | "--max-rows"
        | "--partials"
        | "--top"
        | "--limit"
        | "--max-checked-occurrences"
        | "--word-timeout-ms"
        | "--deadline-ms" => INT,
        "--trace-options" => with_schema(TEXT, f::DIAGNOSTIC),
        "--word-mem-cap-mib" => INT_OR_UNBOUNDED,
        "--work-cap" | "--capture-cap-mib" => INT_OR_UNBOUNDED,
        "--max-suggestion-chars" => with_default(INT, "64"),
        "--max-alternatives" => with_default(INT, "16"),
        "--result-cache-max-mib" => with_default(INT, "256"),
        "--trace-max-paths" => with_schema(with_default(INT, "16"), f::DIAGNOSTIC),
        "--trace-max-depth" => with_schema(with_default(INT, "32"), f::DIAGNOSTIC),
        "--trace-max-events" => with_schema(with_default(INT, "128"), f::DIAGNOSTIC),
        "--trace-max-bytes" => with_schema(with_default(INT, "16777216"), f::DIAGNOSTIC),
        // Strings and lists
        "--retire" => with_schema(repeated(GUIDS), f::RETIRE),
        "--without" => repeated(GUIDS),
        "--expect" | "--expect-guid" | "--allomorphs" => repeated(TEXT),
        "--fw-project" | "--kind" | "--object" | "--stratum" | "--word" => TEXT,
        "--dictionary" => repeated(TEXT),
        "--spelling-marks" => at(repeated(TEXT), Experimental),
        "--text-policy" => at(PATH, Experimental),
        "--lexicon" => at(PATH, Experimental),
        "--morpher-settings" => at(PATH, Experimental),
        "--document-stats-max-bytes" => at(with_default(INT, "8388608"), Experimental),
        "--document-stats-max-docs" => at(with_default(INT, "8"), Experimental),
        "--resource-profile" => at(
            with_default(
                choice(&["low-memory", "balanced", "throughput"]),
                "balanced",
            ),
            Experimental,
        ),
        // Enums
        "--morphemes" => with_default(choice(&["none", "sets"]), "none"),
        "--template-stage" => with_default(choice(&["on", "off"]), "off"),
        "--engine" => with_default(choice(&["hc"]), "hc"),
        "--stats-profile" => choice(&["full", "word-only"]),
        "--stored-analyses" => with_default(choice(&["bounded", "all", "off"]), "bounded"),
        "--direction" => choice(&["analysis", "synthesis"]),
        "--group" => with_default(
            choice(&[
                "word",
                "object",
                "allomorph",
                "morpheme",
                "group",
                "never-fires",
                "gate",
            ]),
            "object",
        ),
        "--sort" => choice(&["time", "no-root", "amp", "uses", "attempts"]),
        // Booleans written bare
        "--all-readings"
        | "--morph-spans"
        | "--rules-fired"
        | "--morph-occurrences"
        | "--rank-readings"
        | "--query-fields"
        | "--analysis-facts"
        | "--work-columns"
        | "--cost-column"
        | "--no-flush"
        | "--cache-pack"
        | "--stats-compact"
        | "--append"
        | "--trace-all"
        | "--json"
        | "--gloss"
        | "--log-guids"
        | "--shadowed"
        | "--include-selectable"
        | "--facts-light"
        | "--light"
        | "--timing"
        | "--wide"
        | "--exclude-censored"
        | "--by-kind"
        | "--digest"
        | "--no-provenance"
        | "--compact"
        | "--full-provenance"
        | "--refuse-listed-stem-guesses" => NONE,
        "--trace-details" => with_schema(NONE, f::TRACE_DETAILS),
        "--guess"
        | "--always-enforce-final-templates"
        | "--remove-redundant-deletion-unapplications" => BOOL,
        "--trace" => optional(PATH),
        "--rule-costs" => at(with_default(optional(INT), "8"), Frozen),
        _ => return None,
    };
    // Levels as recorded in docs/formats/INTERFACES.md.
    Some(match flag {
        "--query-fields" | "--include-selectable" => at(d, Frozen),
        "--analysis-facts"
        | "--engine"
        | "--partials"
        | "--rank-readings"
        | "--start"
        | "--refuse-listed-stem-guesses"
        | "--remove-redundant-deletion-unapplications" => at(d, Experimental),
        "--no-flush" | "--cost-column" => at(d, Experimental),
        _ => d,
    })
}

/// The stability of a command; its flags inherit it unless their own detail sets `level`.
pub(crate) fn command_level(command: &str) -> Option<Level> {
    use Level::{Experimental, Stable};
    Some(match command {
        "batch" | "parse" | "serve" | "import" | "facts" | "grammar-health" | "stats"
        | "stats-cache" | "phonology-examples" | "generate" | "why-not" => Stable,
        "export-fwmd" | "export-hc-xml" | "export-spelling-marks" | "import-fieldworks-words" => {
            Experimental
        }
        "analyze-text"
        | "cost-compare"
        | "keyboard-cost-table"
        | "morpheme-stats"
        | "pack"
        | "readings-histogram"
        | "rule-diagnostics"
        | "find"
        | "screen"
        | "speller-bench"
        | "translate-diff" => Experimental,
        _ => return None,
    })
}

/// The detail of one command beyond its name, summary and flags.
pub(crate) struct CommandDetail {
    /// Every format the command can write, with its `schema` id and `schemaVersion`; streams, TSV and SQLite declare their version here.
    pub(crate) output_schema: &'static [Format],
    /// Exit codes the command returns today and what each means.
    pub(crate) exit_codes: &'static [(u8, &'static str)],
    /// Typed error codes a host can branch on; empty when the command has none (errors are free text on stderr).
    pub(crate) error_codes: &'static [&'static str],
    /// More typed codes owned by the engine crate, listed after `error_codes`.
    pub(crate) engine_error_codes: &'static [&'static str],
    pub(crate) example: Option<&'static str>,
}

const USAGE_EXIT: (u8, &str) = (
    2,
    "usage error: unknown or repeated flag, missing or bad value, wrong argument count",
);

const RAN_EXIT: (u8, &str) = (
    0,
    "ran; an honest non-answer (a capped, timed-out or unknown result) is still 0, with the verdict in the output",
);
const FAILED_EXIT: (u8, &str) = (
    1,
    "ran and failed, or refused the request; the message is on stderr",
);
const PREREQUISITE_EXIT: (u8, &str) = (
    3,
    "a prerequisite is missing: an earlier step's output the command needs is absent",
);

const OK_OR_FAIL: &[(u8, &str)] = &[RAN_EXIT, FAILED_EXIT, USAGE_EXIT];
const OK_FAIL_PREREQUISITE: &[(u8, &str)] = &[RAN_EXIT, FAILED_EXIT, USAGE_EXIT, PREREQUISITE_EXIT];

/// The typed codes a `--json` command's error document can carry beyond the facts of its own: usage and what a grammar load or a failed run gives.
const JSON_ERRORS_GRAMMAR: &[&str] = &["usage", "grammar_load_failed", "bad_request", "internal"];

const fn row(
    output_schema: &'static [Format],
    exit_codes: &'static [(u8, &'static str)],
    error_codes: &'static [&'static str],
    example: Option<&'static str>,
) -> CommandDetail {
    CommandDetail {
        output_schema,
        exit_codes,
        error_codes,
        engine_error_codes: &[],
        example,
    }
}

pub(crate) fn command_detail(command: &str) -> CommandDetail {
    match command {
        "batch" => row(
            &[
                f::BATCH_TSV,
                f::PARSE_ANALYSIS,
                f::DIAGNOSTIC,
                f::RETIRE,
                f::STATS_MANIFEST,
                f::DIAGNOSTICS,
            ],
            OK_OR_FAIL,
            JSON_ERRORS_GRAMMAR,
            Some("pangloss batch grammar.xml words.txt --out out.tsv --threads 4"),
        ),
        "parse" => row(
&[f::TRACE, f::TRACE_DETAILS, f::DIAGNOSTIC, f::DIAGNOSTICS],
            OK_OR_FAIL,
            JSON_ERRORS_GRAMMAR,
            Some("pangloss parse grammar.xml walked"),
        ),
        "serve" => row(
            &[f::SERVE, f::DIAGNOSTIC],
            OK_OR_FAIL,
            &["usage", "grammar_load_failed", "bad_request", "internal"],
            Some("pangloss serve --project project.fwdata"),
        ),
        "rule-diagnostics" => row(
            &[f::RULE_DIAGNOSTICS_TSV],
            OK_OR_FAIL,
            &["usage", "grammar_load_failed", "internal"],
            Some("pangloss rule-diagnostics grammar.xml diagnostics.tsv"),
        ),
        "why-not" => row(
            &[f::WHY_NOT, f::WHY_NOT_ROWS, f::DIAGNOSTICS],
            OK_OR_FAIL,
            JSON_ERRORS_GRAMMAR,
            Some("pangloss why-not grammar.xml walked --expect w1,s1 --json"),
        ),
        "grammar-health" => row(
            &[
                f::GRAMMAR_HEALTH,
                f::COMPILE_ERROR,
                f::SNAPSHOT,
                f::FACTS,
            ],
            OK_OR_FAIL,
            JSON_ERRORS_GRAMMAR,
            Some("pangloss grammar-health project.fwdata --out health.json"),
        ),
        "import" => row(
            &[f::SNAPSHOT, f::DIAGNOSTICS],
            OK_OR_FAIL,
            JSON_ERRORS_GRAMMAR,
            Some("pangloss import project.fwdata --out snapshot.json"),
        ),
        "pack" => row(
            &[f::PACK, f::DIAGNOSTICS],
            OK_OR_FAIL,
            &["usage", "grammar_load_failed", "bad_request", "output_unwritable", "internal"],
            Some("pangloss pack grammar.xml --out lang.pgpack"),
        ),
        "export-fwmd" => row(
            &[f::EXPORT_FWMD],
            OK_OR_FAIL,
            &[
                "usage",
                "bad_request",
                "grammar_load_failed",
                "output_unwritable",
                "internal",
            ],
            Some("pangloss export-fwmd project.fwdata --out texts/ --json"),
        ),
        "export-hc-xml" => CommandDetail {
            engine_error_codes: pg_grammar::HC_XML_REFUSAL_CODES,
            ..row(
                &[f::EXPORT_HC_XML],
                &[
                    RAN_EXIT,
                    (1, "failed or refused; the reasons are on stderr, and in the --json error document's `detail` when a refusal"),
                    USAGE_EXIT,
                ],
                &[
                    "usage",
                    "bad_request",
                    "snapshot_unreadable",
                    "snapshot_invalid",
                    "output_unwritable",
                ],
                Some("pangloss export-hc-xml snapshot.json --out grammar.xml --json"),
            )
        },
        "export-spelling-marks" => row(
            &[f::SPELLING_MARKS],
            OK_OR_FAIL,
            &[
                "usage",
                "bad_request",
                "snapshot_unreadable",
                "output_unwritable",
            ],
            Some("pangloss export-spelling-marks project.fwdata --out swh.pgmarks.json"),
        ),
        "import-fieldworks-words" => row(
            &[f::WORD_LISTS, f::IMPORT_WORDS_RESULT],
            OK_OR_FAIL,
            &[
                "usage",
                "bad_request",
                "dictionary_not_found",
                "dictionary_unreadable",
                "dictionary_malformed",
                "output_unwritable",
            ],
            Some("pangloss import-fieldworks-words --language swh --dir ~/hunspell --out swh.words.json"),
        ),
        "facts" => row(
            &[f::FACTS_RESULT, f::FACTS],
            OK_FAIL_PREREQUISITE,
            &[
                "usage",
                "missing_prerequisite",
                "invalid_context",
                "unsupported_context_version",
                "invalid_snapshot",
                "unsupported_snapshot_version",
                "unsupported_facts_source",
                "model_mismatch",
                "compile_failed",
                "output_exists",
                "input_output_collision",
                "stats_context_mismatch",
                "stats_run_unavailable",
                "facts_write_failed",
            ],
            Some("pangloss facts snapshot.json --out facts.sqlite --context context.json"),
        ),
        "stats" => row(
            &[f::STATS_ROWS, f::STATS_CACHE],
            &[
                RAN_EXIT,
                FAILED_EXIT,
                USAGE_EXIT,
                (3, "the cache holds no per-object facts (a word-only run)"),
            ],
            &["usage", "missing_prerequisite", "internal"],
            None,
        ),
        "cost-compare" => row(&[f::COST_COMPARE], OK_FAIL_PREREQUISITE, &["usage", "missing_prerequisite", "internal"], None),
        "translate-diff" => row(
            &[f::TRANSLATE_DIFF],
            OK_OR_FAIL,
            &[
                "usage",
                "grammar_load_failed",
                "bad_request",
                "output_unwritable",
                "internal",
            ],
            Some("pangloss translate-diff before.pgpack after.pgpack words.txt --json"),
        ),
        "morpheme-stats" => row(&[f::MORPHEME_STATS, f::DIAGNOSTICS], OK_OR_FAIL, &["usage", "grammar_load_failed", "bad_request", "output_unwritable", "internal"], Some("pangloss morpheme-stats grammar.xml text.txt --out stats.json")),
        "readings-histogram" => row(&[f::READINGS_HISTOGRAM, f::DIAGNOSTICS], OK_OR_FAIL, JSON_ERRORS_GRAMMAR, None),
        "analyze-text" => row(&[f::TEXT_ANALYSIS, f::DIAGNOSTICS], OK_OR_FAIL, JSON_ERRORS_GRAMMAR, None),
        "phonology-examples" => row(&[f::PHONOLOGY_EXAMPLES, f::DIAGNOSTICS], OK_OR_FAIL, JSON_ERRORS_GRAMMAR, None),
        "generate" => row(&[f::GENERATE_ROWS, f::DIAGNOSTICS], OK_OR_FAIL, JSON_ERRORS_GRAMMAR, None),
        "screen" => row(
            &[f::SCREEN_ROWS, f::SCREEN],
            OK_OR_FAIL,
            &["usage", "grammar_load_failed", "bad_request", "not_implemented", "output_unwritable", "internal"],
            Some("pangloss screen grammar.xml wordforms.tsv --out rows.jsonl --summary-out summary.json"),
        ),
        "find" => row(
            &[f::FIND_ROWS],
            OK_OR_FAIL,
            &["usage", "grammar_load_failed", "bad_request", "output_unwritable", "internal"],
            Some("pangloss find grammar.xml --file text.txt --query affix:abc --json"),
        ),
        "keyboard-cost-table" => row(
            &[f::COST_TABLE],
            OK_OR_FAIL,
            &["usage", "bad_request", "unknown_keyboard", "output_unwritable", "internal"],
            Some("pangloss keyboard-cost-table --language fr --out fr.costTable.json"),
        ),
        "speller-bench" => row(
            &[f::SPELLER_BENCH],
            OK_OR_FAIL,
            &["usage", "grammar_load_failed", "bad_request", "output_unwritable", "internal"],
            Some("pangloss speller-bench --grammar g.xml --corpus words.tsv --lang und --output bench.json"),
        ),
        "stats-cache" => row(&[], OK_OR_FAIL, JSON_ERRORS_GRAMMAR, None),
        _ => row(&[], OK_OR_FAIL, &[], None),
    }
}

/// One environment variable the binary reads. All are experimental developer or path knobs.
#[derive(Serialize)]
pub(crate) struct EnvVar {
    pub(crate) name: &'static str,
    pub(crate) level: Level,
    /// Whether the variable can change which parses are found.
    pub(crate) changes_results: bool,
    pub(crate) summary: &'static str,
}

const fn knob(name: &'static str, summary: &'static str) -> EnvVar {
    EnvVar {
        name,
        level: Level::Experimental,
        changes_results: false,
        summary,
    }
}

/// The variables the `pangloss` binary and its engine crates read outside tests, as listed in `docs/formats/INTERFACES.md`.
pub(crate) const ENVIRONMENT: &[EnvVar] = &[
    EnvVar {
        changes_results: true,
        ..knob(
            "HC_RSL",
            "required-slot lookahead setting; changes which parses are found",
        )
    },
    knob(
        "HC_STEP_STATS",
        "per-word step counters; refused by --result-cache",
    ),
    knob(
        "HC_FST_PROFILE",
        "per-word FST profile; refused by --result-cache",
    ),
    knob(
        "HC_FRONTIER_STATS",
        "per-word frontier counters; refused by --result-cache",
    ),
    knob(
        "HC_WORD_STATS",
        "per-word statistics; refused by --result-cache",
    ),
    knob(
        "HC_ALT_YIELD",
        "alternative-yield counters; refused by --result-cache",
    ),
    knob(
        "HC_BRANCH_CENSUS",
        "branch census counters; refused by --result-cache",
    ),
    knob(
        "HC_ALLOC_STATS",
        "allocation counters; counts only in an alloc-trace build",
    ),
    knob("HC_APPLY_PATH_BUDGET", "FST apply path allowance"),
    knob("HC_APPLY_CANDIDATE_BUDGET", "FST apply candidate allowance"),
    knob(
        "HC_DERIV_CHAIN_DEPTH_BUDGET",
        "FST derivation chain depth allowance",
    ),
    knob(
        "HC_COMPOUND_CHAIN_DEPTH_BUDGET",
        "FST compound chain depth allowance",
    ),
    knob("HC_PREEXPAND_PROBE_CAP", "FST pre-expansion probe cap"),
    knob(
        "PANGLOSS_CGROUP_DELEGATED_ROOT",
        "delegated cgroup root for worker containment (Linux)",
    ),
    knob("XDG_CACHE_HOME", "cache root on Linux"),
    knob("XDG_DATA_HOME", "data root on Linux"),
    knob("LOCALAPPDATA", "cache and data root on Windows"),
    knob("HOME", "home directory fallback for cache and data roots"),
];
