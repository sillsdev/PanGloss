//! `pangloss screen`: FST-only yes/no/undecided over a wordform list (docs/formats/screen.md).

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::time::Instant;

use pg_foma::cascade_intersect::query::{resolve, MemberStatus, QuerySpec, ResolvedQuery};
use pg_foma::cascade_intersect::{build_cascade, head_class, BuildError};
use pg_foma::env_witness::WitnessIndex;
use pg_foma_runtime::cascade::analyzer::CascadeAnalyzer;
use pg_foma_runtime::cascade::layer::{ReduceCaps, ScreenLayers};
use pg_foma_runtime::cascade::screen::{Screen, ScreenCaps, ScreenReason, Screened};
use pg_foma_runtime::cascade::BuildMeter;
use pg_foma_runtime::cascade::NfaLayer;
use pg_foma_runtime::cascade::{with_query_screen, MarkSpec, QueryAnswer, QueryCaps};
use pg_grammar::model::Grammar;
use serde::Serialize;
use serde_json::{json, Value};

use crate::cli_args::usage;
use crate::cli_error;
use crate::formats::SCREEN;
use crate::screen_query::{self, Cell, Cells, QueryRun, Reasons, RowQueries, RowReasons};

/// The `reason` of a `no` for a wordform the grammar's character table cannot segment, the parser's invalid shape.
const SHAPE_INVALID: &str = "shape.invalid";

/// The `reason` of every `undecided` when the host guesses roots: HermitCrab then parses words whose root is not in the lexicon, which the cascade cannot model. The same code as the conformance gate.
const GUESS_ROOTS_REASON: &str = "construct.guess-roots";

/// The refusal (code, detail) reported when the grammar's `GuessRoots` setting is on: the build is reported refused and every wordform is `undecided`, never `no`.
fn guess_roots_refusal(grammar: &Grammar) -> Option<(String, String)> {
    grammar.guess_roots.then(|| {
        (
            GUESS_ROOTS_REASON.to_string(),
            "the grammar guesses roots, so HermitCrab parses words whose root is not in the lexicon; the cascade has no lexicon for them".to_string(),
        )
    })
}

/// Applies `--guess[=bool]` as `batch` does, overriding the project's `GuessRoots`, and returns the summary's `guessRoots`: the effective setting and where it came from. The refusal and every `no` are relative to that setting.
fn apply_guess_flag(grammar: &mut Grammar, flag: Option<bool>) -> Value {
    if let Some(guess) = flag {
        grammar.guess_roots = guess;
    }
    json!({
        "effective": grammar.guess_roots,
        "source": if flag.is_some() { "flag" } else { "project" },
    })
}

/// The cascade analyzer for `grammar`, or the refusal that stands in for it. A guess-roots grammar is refused before the cascade is built, since the build would be discarded.
fn analyzer_or_refusal(
    grammar: &Grammar,
    meter: &mut BuildMeter,
) -> (Option<CascadeAnalyzer>, Option<(String, String)>) {
    if let Some(refusal) = guess_roots_refusal(grammar) {
        return (None, Some(refusal));
    }
    match build_cascade(grammar, false, meter) {
        Ok((layers, _)) => (Some(CascadeAnalyzer::new(layers)), None),
        Err(error) => (None, Some(refusal_of(&error))),
    }
}

/// The summary's `build` object.
fn build_json(refusal: &Option<(String, String)>) -> Value {
    match refusal {
        None => json!({"status": "built"}),
        Some((code, text)) => json!({"status": "refused", "reason": code, "detail": text}),
    }
}

/// Grammar warnings the summary lists before it only counts them.
const MAX_LISTED_WARNINGS: usize = 20;

/// One input line that names a wordform.
#[derive(Debug)]
struct Entry {
    /// 0-based input line, blank lines included.
    index: usize,
    wordform: String,
    count: u64,
}

#[derive(Debug)]
struct Input {
    entries: Vec<Entry>,
    blank_lines: usize,
}

/// Parses `wordform<TAB>count`; a line with no count counts once. Every fault names its line, and nothing is written before the whole file is read.
fn parse_input(text: &str, path: &str) -> Result<Input, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut entries = Vec::new();
    let mut blank_lines: usize = 0;
    for (index, line) in text.split('\n').enumerate() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.trim().is_empty() {
            blank_lines += 1;
            continue;
        }
        let bad = |why: String| cli_error::bad_request(format!("{path} line {}: {why}", index + 1));
        let mut fields = line.split('\t');
        let wordform = fields.next().unwrap_or("");
        let count = match (fields.next(), fields.next()) {
            (None, _) => 1,
            (Some(count), None) => count.trim().parse::<u64>().map_err(|_| {
                bad(format!(
                    "the count `{}` is not a non-negative integer",
                    count.trim()
                ))
            })?,
            (Some(_), Some(_)) => {
                return Err(bad(
                    "expected `wordform<TAB>count`, found more than two fields".to_string(),
                ))
            }
        };
        if wordform.trim().is_empty() {
            return Err(bad("the wordform is empty".to_string()));
        }
        entries.push(Entry {
            index,
            wordform: wordform.to_string(),
            count,
        });
    }
    // `split` yields one final empty piece after the closing newline; it is not a blank line of the file.
    if text.ends_with('\n') {
        blank_lines = blank_lines.saturating_sub(1);
    }
    if entries.is_empty() {
        return Err(cli_error::bad_request(format!(
            "{path} holds no wordforms; expected one `wordform<TAB>count` per line"
        )));
    }
    Ok(Input {
        entries,
        blank_lines,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Yes,
    No,
    Undecided,
}

impl Verdict {
    fn label(self) -> &'static str {
        match self {
            Verdict::Yes => "yes",
            Verdict::No => "no",
            Verdict::Undecided => "undecided",
        }
    }
}

#[derive(Serialize)]
struct Row<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    index: usize,
    wordform: &'a str,
    outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    queries: Option<RowQueries<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    uses: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    affected: Option<&'static str>,
    #[serde(rename = "queryReasons", skip_serializing_if = "Option::is_none")]
    query_reasons: Option<RowReasons<'a>>,
}

/// A stable code from a construct's name: `phonology rules` is `construct.phonology-rules`.
fn construct_code(construct: &str) -> String {
    let slug: Vec<&str> = construct
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect();
    format!("construct.{}", slug.join("-").to_ascii_lowercase())
}

/// Why the cascade could not be built, as the code every wordform then carries and the text the summary keeps.
fn refusal_of(error: &BuildError) -> (String, String) {
    let code = match error {
        BuildError::Refused(refusal) => construct_code(refusal.construct),
        BuildError::Budget(_) => "budget.construction".to_string(),
        BuildError::Accounting(_) => "construct.accounting".to_string(),
    };
    (code, error.text())
}

#[derive(Default)]
struct Tally {
    rows: [u64; 3],
    tokens: [u64; 3],
    reasons: BTreeMap<String, (u64, u64)>,
    no_reasons: BTreeMap<String, (u64, u64)>,
}

impl Tally {
    fn add(&mut self, verdict: Verdict, reason: Option<&str>, count: u64) {
        let slot = verdict as usize;
        self.rows[slot] += 1;
        self.tokens[slot] = self.tokens[slot].saturating_add(count);
        if let Some(reason) = reason {
            let map = if verdict == Verdict::Undecided {
                &mut self.reasons
            } else {
                &mut self.no_reasons
            };
            let entry = map.entry(reason.to_string()).or_default();
            entry.0 += 1;
            entry.1 = entry.1.saturating_add(count);
        }
    }
}

/// What answers a wordform: the built screen, or the reason every wordform is undecided.
enum Answerer<'a, 'l> {
    Screen {
        grammar: &'a Grammar,
        analyzer: &'a CascadeAnalyzer,
        screen: Box<Screen<'l>>,
        back: Option<Box<pg_foma_runtime::cascade::backward::BackScreen>>,
    },
    Refused(String),
}

/// A wordform on the cascade's character tape, or the answer it gets without a screen.
enum Tokenized {
    Tokens(Vec<u32>),
    /// The character table cannot segment it: the parser rejects it too.
    InvalidShape,
    /// A character is outside the cascade alphabet.
    UnknownCharacter,
    /// The grammar has no surface stratum.
    NoLayers,
}

impl Answerer<'_, '_> {
    fn tokenize(&self, wordform: &str) -> Option<Tokenized> {
        let Answerer::Screen {
            grammar, analyzer, ..
        } = self
        else {
            return None;
        };
        let Some(surface) = grammar.strata.last() else {
            return Some(Tokenized::NoLayers);
        };
        let table = &grammar.char_tables[surface.table.0 as usize];
        let nfd = pg_grammar::nfd::nfd(wordform);
        // The parser rejects a shape its character table cannot segment; the screen says so too.
        if pg_grammar::segment::segment(table, &nfd).is_err() {
            return Some(Tokenized::InvalidShape);
        }
        let ids = &analyzer.layers().char_ids;
        let tokens: Option<Vec<u32>> = nfd.chars().map(|c| ids.get(&c).copied()).collect();
        Some(tokens.map_or(Tokenized::UnknownCharacter, Tokenized::Tokens))
    }

    fn answer(&mut self, wordform: &str) -> (Verdict, Option<String>) {
        let tokenized = self.tokenize(wordform);
        match (self, tokenized) {
            (Answerer::Refused(code), _) => (Verdict::Undecided, Some(code.clone())),
            (_, Some(Tokenized::NoLayers)) => (
                Verdict::Undecided,
                Some(ScreenReason::NoLayers.code().to_string()),
            ),
            (_, Some(Tokenized::InvalidShape)) => (Verdict::No, Some(SHAPE_INVALID.to_string())),
            (_, Some(Tokenized::UnknownCharacter)) => (
                Verdict::Undecided,
                Some(ScreenReason::TokenOutsideAlphabet.code().to_string()),
            ),
            (
                Answerer::Screen {
                    back: Some(back), ..
                },
                Some(Tokenized::Tokens(tokens)),
            ) => {
                use pg_foma_runtime::cascade::backward::BackAnswer;
                let t0 = Instant::now();
                let before = back.stats;
                back.stats.max_states = 0;
                let answer = back.screen(&tokens);
                if std::env::var("PG_TMP_BACKWARD_TRACE").is_ok() {
                    let s = back.stats;
                    #[allow(clippy::print_stderr)]
                    {
                        eprintln!(
                            "BW\t{}\t{:.3}\t{:?}\t{}\t{}\t{}\t{}",
                            tokens.len(),
                            t0.elapsed().as_secs_f64() * 1e3,
                            answer,
                            s.preimages - before.preimages,
                            s.memo_hits - before.memo_hits,
                            s.max_states,
                            s.steps - before.steps
                        );
                    }
                }
                match answer {
                    BackAnswer::Yes => (Verdict::Yes, None),
                    BackAnswer::No => (Verdict::No, None),
                    BackAnswer::Undecided(s) => {
                        (Verdict::Undecided, Some(format!("budget.back-{s:?}")))
                    }
                }
            }
            (Answerer::Screen { screen, .. }, Some(Tokenized::Tokens(tokens))) => {
                match screen.screen(&tokens) {
                    Screened::Yes => (Verdict::Yes, None),
                    Screened::No => (Verdict::No, None),
                    Screened::Undecided(reason) => {
                        (Verdict::Undecided, Some(reason.code().to_string()))
                    }
                }
            }
            (Answerer::Screen { .. }, None) => unreachable!("a screen always tokenizes"),
        }
    }
}

/// Answers every query for every input row; queries needing no screen keep one answer for all rows.
fn run_queries(
    specs: &[QuerySpec],
    resolved: Vec<ResolvedQuery>,
    answerer: &mut Answerer<'_, '_>,
    built: Option<(&CascadeAnalyzer, &ScreenLayers<'_>)>,
    entries: &[Entry],
    reasons: &mut Reasons,
    max_cell_bytes: u64,
) -> Vec<QueryRun> {
    if specs.is_empty() {
        return Vec::new();
    }
    let tokenized: Vec<Option<Tokenized>> = entries
        .iter()
        .map(|e| answerer.tokenize(&e.wordform))
        .collect();
    let refused = match answerer {
        Answerer::Refused(code) => Some(code.clone()),
        Answerer::Screen { .. } => None,
    };
    let mut witness: Option<Result<WitnessIndex, String>> = None;
    let mut cell_bytes: u64 = 0;
    let row_bytes =
        (entries.len() as u64).saturating_mul(std::mem::size_of::<(Cell, Option<u32>)>() as u64);
    specs
        .iter()
        .zip(resolved)
        .map(|(spec, query)| {
            let uniform = |query: ResolvedQuery,
                           refusal: Option<&'static str>,
                           cell: Cell,
                           code: Option<&str>,
                           reasons: &mut Reasons| QueryRun {
                name: spec.name.clone(),
                resolved: query,
                refusal,
                cells: Cells::All(cell, code.map(|c| reasons.id(c))),
                build_seconds: 0.0,
                run_seconds: 0.0,
                carriers: 0,
                stats: None,
                env_gate: None,
                head: None,
            };
            if let Some(code) = query.code {
                return uniform(query, Some(code), Cell::Undecided, Some(code), reasons);
            }
            if let Some(code) = &refused {
                return uniform(query, None, Cell::Undecided, Some(code), reasons);
            }
            if query.status == MemberStatus::Absent {
                return uniform(query, None, Cell::No, None, reasons);
            }
            if let Some(code) = query.undecided {
                return uniform(query, None, Cell::Undecided, Some(code), reasons);
            }
            if cell_bytes.saturating_add(row_bytes) > max_cell_bytes {
                return uniform(
                    query,
                    Some(screen_query::CELLS_BUDGET),
                    Cell::Undecided,
                    Some(screen_query::CELLS_BUDGET),
                    reasons,
                );
            }
            cell_bytes += row_bytes;
            let (analyzer, _) = built.expect("a screen answerer has its layers");
            let Answerer::Screen { grammar, .. } = &*answerer else {
                unreachable!("a screen answerer has its grammar")
            };
            let grammar: &Grammar = grammar;
            // #839: a word with no witness for any surface environment of an environment query is `no` without the marked screen.
            let mut env_gate = None;
            let mut needs = vec![true; tokenized.len()];
            if let Some(gate) = &query.env_gate {
                match witness.get_or_insert_with(|| WitnessIndex::build(grammar)) {
                    Ok(index) if index.informative() => {
                        let compiled: Vec<_> = gate
                            .envs
                            .iter()
                            .map(|e| index.compile(grammar, e))
                            .collect();
                        let mut answered = 0u64;
                        for (i, t) in tokenized.iter().enumerate() {
                            if let Some(Tokenized::Tokens(_)) = t {
                                let word: Vec<char> =
                                    pg_grammar::nfd::nfd(&entries[i].wordform).chars().collect();
                                if !compiled.iter().any(|c| index.witness(c, &word)) {
                                    needs[i] = false;
                                    answered += 1;
                                }
                            }
                        }
                        env_gate = Some(json!({
                            "status": "applied",
                            "environments": gate.envs.len(),
                            "answeredNo": answered,
                        }));
                    }
                    Ok(_) => {
                        env_gate = Some(json!({
                            "status": "unavailable",
                            "reason": "construct.morphology-rows",
                        }));
                    }
                    Err(reason) => {
                        env_gate = Some(json!({"status": "unavailable", "reason": reason}));
                    }
                }
            } else if let Some(why) = query.env_gate_wide {
                env_gate = Some(json!({"status": "wide", "reason": why}));
            }
            let fixed = |t: &Option<Tokenized>, reasons: &mut Reasons| match t {
                Some(Tokenized::Tokens(_)) => None,
                Some(Tokenized::InvalidShape) => Some((Cell::No, None)),
                Some(Tokenized::NoLayers) => Some((
                    Cell::Undecided,
                    Some(reasons.id(ScreenReason::NoLayers.code())),
                )),
                Some(Tokenized::UnknownCharacter) | None => Some((
                    Cell::Undecided,
                    Some(reasons.id(ScreenReason::TokenOutsideAlphabet.code())),
                )),
            };
            let started = Instant::now();
            let (cells, build_seconds, run_seconds, carriers, stats, head_json) = if needs
                .iter()
                .any(|n| *n)
            {
                // A compound-rule query runs its compounding rules on a stack whose `Lex` holds only the roots that can head them (#832).
                let full = &analyzer.layers().layers;
                let restricted = query
                    .head
                    .as_ref()
                    .and_then(|h| head_class::restricted_layers(grammar, full, &h.keep));
                let passes: Vec<(&[NfaLayer], &MarkSpec)> = match (&query.head, &restricted) {
                    (Some(h), Some(stack)) => {
                        let mut v: Vec<(&[NfaLayer], &MarkSpec)> =
                            vec![(stack.as_slice(), &h.compound)];
                        if let Some(o) = &h.other {
                            v.push((full.as_slice(), o));
                        }
                        v
                    }
                    _ => vec![(full.as_slice(), &query.mark)],
                };
                let mut answers: Vec<Option<QueryAnswer>> = vec![None; tokenized.len()];
                let (mut run_seconds, mut carriers) = (0.0, 0);
                let mut sum = (0usize, 0usize, 0u64);
                let mut pass_counts = Vec::new();
                for (layers, mark) in &passes {
                    let counts = with_query_screen(layers, mark, QueryCaps::default(), |screen| {
                        let run_started = Instant::now();
                        let mut counts = [0u64; 3];
                        for (i, t) in tokenized.iter().enumerate() {
                            if let (None, Some(Tokenized::Tokens(tokens))) = (fixed(t, reasons), t)
                            {
                                if needs[i] {
                                    let a = screen.answer(tokens);
                                    counts[match a {
                                        QueryAnswer::Maybe => 0,
                                        QueryAnswer::No => 1,
                                        QueryAnswer::Undecided(_) => 2,
                                    }] += 1;
                                    answers[i] = Some(match answers[i] {
                                        Some(prev) => prev.or(a),
                                        None => a,
                                    });
                                }
                            }
                        }
                        let stats = screen.stats();
                        run_seconds += run_started.elapsed().as_secs_f64();
                        carriers += screen.carriers();
                        sum.0 += stats.dstates;
                        sum.1 += stats.tuples;
                        sum.2 += stats.bytes;
                        counts
                    });
                    pass_counts.push(counts);
                }
                let build_seconds = started.elapsed().as_secs_f64() - run_seconds;
                let cells: Vec<(Cell, Option<u32>)> = tokenized
                    .iter()
                    .enumerate()
                    .map(|(i, t)| match (fixed(t, reasons), t) {
                        (Some(cell), _) => cell,
                        (None, Some(Tokenized::Tokens(_))) if needs[i] => {
                            screen_query::cell_of(answers[i].expect("a screened word has an answer"), reasons)
                        }
                        (None, _) => (Cell::No, None),
                    })
                    .collect();
                let head_json = query.head.as_ref().map(|h| {
                    let named = |c: &[u64; 3]| json!({"maybe": c[0], "no": c[1], "undecided": c[2]});
                    json!({
                        "status": if restricted.is_some() { "restricted" } else { "wide" },
                        "keptRoots": h.keep.len() - h.excluded,
                        "excludedRoots": h.excluded,
                        "closureCapFallbacks": h.cap_fallbacks,
                        "compound": pass_counts.first().map(named),
                        "other": if restricted.is_some() { pass_counts.get(1).map(named) } else { None },
                    })
                });
                (cells, build_seconds, run_seconds, carriers, Some(sum), head_json)
            } else {
                let cells = tokenized
                    .iter()
                    .map(|t| fixed(t, reasons).unwrap_or((Cell::No, None)))
                    .collect();
                (cells, 0.0, started.elapsed().as_secs_f64(), 0, None, None)
            };
            QueryRun {
                name: spec.name.clone(),
                resolved: query,
                refusal: None,
                cells: Cells::Rows(cells),
                build_seconds,
                run_seconds,
                carriers,
                stats,
                env_gate,
                head: head_json,
            }
        })
        .collect()
}

fn create(path: &str, what: &str) -> Result<File, String> {
    File::create(path)
        .map_err(|e| cli_error::typed("output_unwritable", format!("{what} {path}: {e}")))
}

fn same(left: &str, right: &str) -> bool {
    crate::same_path(
        &crate::path_key(Path::new(left)),
        &crate::path_key(Path::new(right)),
    )
}

fn check_paths(
    grammar: &str,
    wordlist: &str,
    out: Option<&str>,
    summary: &str,
) -> Result<(), String> {
    for (label, path) in [
        ("grammar", Some(grammar)),
        ("word list", Some(wordlist)),
        ("--out", out),
    ] {
        if let Some(path) = path {
            if same(path, summary) {
                return Err(usage(format!(
                    "--summary-out cannot overwrite the {label} path: {summary}"
                )));
            }
            if label != "--out" {
                if let Some(out) = out {
                    if same(path, out) {
                        return Err(usage(format!(
                            "--out cannot overwrite the {label} path: {out}"
                        )));
                    }
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn run_screen(args: &[String]) -> Result<(), String> {
    let mut error_path = None;
    let result = screen_inner(args, &mut error_path);
    if let (Err(text), Some(path)) = (&result, &error_path) {
        let document = cli_error::CliError::from_text(text).document("screen");
        let _ = fs::write(path, format!("{document}\n"));
    }
    result
}

/// `error_path` is set once the output paths are known safe to write; a failure after that point leaves a `pangloss.error` document there instead of a summary.
fn screen_inner(args: &[String], error_path: &mut Option<String>) -> Result<(), String> {
    let cli = crate::cli_args::parse("screen", args)?;
    let grammar_path = cli.positionals()[0].as_str();
    let wordlist_path = cli.positionals()[1].as_str();
    let out_path = cli.value("--out");
    let morphemes = cli.value("--morphemes").unwrap_or("none");
    let Some(summary_path) = cli.value("--summary-out") else {
        return Err(usage(
            "--summary-out <path> is required: the summary is a separate document from the rows",
        ));
    };
    check_paths(grammar_path, wordlist_path, out_path, summary_path)?;
    *error_path = Some(summary_path.to_string());
    if morphemes == "sets" {
        return Err(cli_error::typed(
            "not_implemented",
            "--morphemes sets is not implemented yet: this slice answers yes, no or undecided per wordform with no morpheme sets; pass --morphemes none (the default)",
        ));
    }

    let specs = match cli.value("--query") {
        Some(path) => {
            let text = fs::read_to_string(path)
                .map_err(|e| cli_error::bad_request(format!("read {path}: {e}")))?;
            screen_query::parse_queries(&text, path)?
        }
        None => Vec::new(),
    };

    let bytes = fs::read(wordlist_path)
        .map_err(|e| cli_error::bad_request(format!("read {wordlist_path}: {e}")))?;
    let text = String::from_utf8(bytes)
        .map_err(|e| cli_error::bad_request(format!("{wordlist_path} is not UTF-8: {e}")))?;
    let input = parse_input(&text, wordlist_path)?;
    drop(text);

    let load_started = Instant::now();
    let grammar_bytes = fs::read(grammar_path)
        .map_err(|e| cli_error::grammar_load_failed(format!("read {grammar_path}: {e}")))?;
    let fingerprint = format!(
        "sha256:{}",
        crate::stats_manifest::sha256_hex(&grammar_bytes)
    );
    drop(grammar_bytes);
    let loaded = crate::load_grammar_impl(grammar_path, false, crate::StatsIdentityRequest::None)
        .map_err(|error| error.into_command_error())?;
    let mut grammar = loaded.grammar;
    let guess_roots = apply_guess_flag(
        std::sync::Arc::get_mut(&mut grammar).expect("the loader hands over the only reference"),
        cli.boolean("--guess"),
    );
    let warnings: Vec<String> = loaded.warnings.iter().map(|w| w.to_string()).collect();
    let load_seconds = load_started.elapsed().as_secs_f64();

    let build_started = Instant::now();
    let mut meter = BuildMeter::default_limits();
    let (build_bytes, build_steps) = meter.limits();
    let caps = ScreenCaps::default();
    let (analyzer, refusal) = analyzer_or_refusal(&grammar, &mut meter);
    // the screen reads each layer determinised, trimmed and minimised once, not the raw NFAs (#669)
    let reduced = analyzer
        .as_ref()
        .map(|a| a.layers().screen_layers(ReduceCaps::default()));
    let refs = reduced.as_ref().map(|r| r.refs());
    let per_layer = analyzer
        .as_ref()
        .filter(|_| std::env::var("PG_TMP_BACKWARD").is_ok())
        .map(|a| ScreenLayers::build_per_layer(&a.layers().layers, ReduceCaps::default()));
    let per_layer_refs = per_layer.as_ref().map(|r| r.refs());
    let mut answerer = match (&analyzer, &refs, &refusal) {
        (_, _, Some((code, _))) => Answerer::Refused(code.clone()),
        (Some(analyzer), Some(refs), _) => {
            let screen = Screen::new(refs, caps);
            #[allow(clippy::print_stderr)]
            let back = per_layer_refs.as_ref().map(|back_refs| {
                let t0 = Instant::now();
                let b = pg_foma_runtime::cascade::backward::BackScreen::new(back_refs, {
                    let mut c = pg_foma_runtime::cascade::backward::BackCaps::default();
                    if let Some(v) = std::env::var("PG_TMP_BACKWARD_STEPS")
                        .ok()
                        .and_then(|v| v.parse().ok())
                    {
                        c.max_steps = v;
                        c.max_states = usize::MAX;
                    }
                    c
                });
                if std::env::var("PG_TMP_BACKWARD_LAYERS").is_ok() {
                    for (k, n) in analyzer.layers().names.iter().enumerate() {
                        eprintln!("  name {k} {n}");
                    }
                }
                eprintln!(
                    "BACK layers {} distinct {} table_ms {:.1}",
                    back_refs.len(),
                    b.distinct_tables(),
                    t0.elapsed().as_secs_f64() * 1e3
                );
                let mut b = b;
                b.trace = std::env::var("PG_TMP_BACKWARD_LAYERS").is_ok();
                if b.trace {
                    for (k, d) in b.describe().iter().enumerate() {
                        eprintln!(
                            "  layer {k} table {} states {} eps-out {} out {}",
                            d.0, d.1, d.2, d.3
                        );
                    }
                }
                b.brz = std::env::var("PG_TMP_BACKWARD_BRZ").is_ok();
                b.bisim = std::env::var("PG_TMP_BACKWARD_BISIM").is_ok();
                if let Some(k) = std::env::var("PG_TMP_BACKWARD_NFA_FROM")
                    .ok()
                    .and_then(|v| v.parse::<usize>().ok())
                {
                    b.nfa_from = k;
                }
                if let Some(m) = std::env::var("PG_TMP_BACKWARD_MEET")
                    .ok()
                    .and_then(|v| v.parse::<usize>().ok())
                {
                    let t1 = Instant::now();
                    let r = b.precompute_top(
                        m,
                        pg_foma_runtime::cascade::backward::BackCaps {
                            max_states: 2_000_000,
                            max_steps: 4_000_000_000,
                        },
                    );
                    match r {
                        Ok(log) => eprintln!(
                            "TOP m {m} states {:?} ms {:.1}",
                            log.iter().map(|x| x.1).collect::<Vec<_>>(),
                            t1.elapsed().as_secs_f64() * 1e3
                        ),
                        Err(e) => eprintln!(
                            "TOP m {m} failed {e:?} ms {:.1}",
                            t1.elapsed().as_secs_f64() * 1e3
                        ),
                    }
                }
                Box::new(b)
            });
            match screen.refusal() {
                Some(reason) => Answerer::Refused(reason.code().to_string()),
                None => Answerer::Screen {
                    grammar: &grammar,
                    analyzer,
                    screen: Box::new(screen),
                    back,
                },
            }
        }
        _ => unreachable!("a build either yields layers or a refusal"),
    };
    let phonology = analyzer
        .as_ref()
        .map_or(&[][..], |a| a.layers().phonology.as_slice());
    let resolved: Vec<ResolvedQuery> = specs
        .iter()
        .map(|spec| resolve(&grammar, phonology, spec))
        .collect();
    let build_seconds = build_started.elapsed().as_secs_f64();

    let run_started = Instant::now();
    let mut interned = Reasons::default();
    let query_runs = run_queries(
        &specs,
        resolved,
        &mut answerer,
        analyzer.as_ref().zip(reduced.as_ref()),
        &input.entries,
        &mut interned,
        screen_query::MAX_CELL_BYTES,
    );
    let sink: Box<dyn Write> = match out_path {
        Some(path) => Box::new(create(path, "write")?),
        None => Box::new(io::stdout().lock()),
    };
    let mut rows = BufWriter::with_capacity(1 << 16, sink);
    let mut tally = Tally::default();
    let mut distinct = HashSet::new();
    for (row_index, entry) in input.entries.iter().enumerate() {
        let (verdict, reason) = answerer.answer(&entry.wordform);
        tally.add(verdict, reason.as_deref(), entry.count);
        distinct.insert(pg_grammar::nfd::nfd(&entry.wordform));
        let queries = (!query_runs.is_empty()).then(|| {
            RowQueries(
                query_runs
                    .iter()
                    .map(|run| (run.name.as_str(), run.cell(row_index).0.label()))
                    .collect(),
            )
        });
        let query_reasons = (!query_runs.is_empty())
            .then(|| {
                query_runs
                    .iter()
                    .filter_map(|run| {
                        run.cell(row_index)
                            .1
                            .map(|r| (run.name.as_str(), interned.code(r)))
                    })
                    .collect::<Vec<_>>()
            })
            .filter(|v| !v.is_empty())
            .map(RowReasons);
        let uses: Vec<&str> = query_runs
            .iter()
            .filter(|run| run.cell(row_index).0 == Cell::Maybe)
            .map(|run| run.name.as_str())
            .collect();
        let row_affected = (!query_runs.is_empty()).then(|| {
            screen_query::affected(
                query_runs.iter().map(|run| run.cell(row_index).0),
                verdict == Verdict::No,
            )
        });
        let row = Row {
            kind: "screen-row",
            index: entry.index,
            wordform: &entry.wordform,
            outcome: verdict.label(),
            reason: reason.as_deref(),
            queries,
            uses,
            affected: row_affected,
            query_reasons,
        };
        serde_json::to_writer(&mut rows, &row).map_err(|e| e.to_string())?;
        rows.write_all(b"\n")
            .map_err(|e| cli_error::typed("output_unwritable", format!("write rows: {e}")))?;
    }
    rows.flush()
        .map_err(|e| cli_error::typed("output_unwritable", format!("write rows: {e}")))?;
    drop(rows);
    let run_seconds = run_started.elapsed().as_secs_f64();

    let stats = match &answerer {
        Answerer::Screen { screen, .. } => Some(screen.stats()),
        Answerer::Refused(_) => None,
    };
    let reasons: serde_json::Map<String, Value> = tally
        .reasons
        .iter()
        .map(|(code, (rows, _))| (code.clone(), json!(rows)))
        .collect();
    let no_reasons: serde_json::Map<String, Value> = tally
        .no_reasons
        .iter()
        .map(|(code, (rows, _))| (code.clone(), json!(rows)))
        .collect();
    let no_reason_tokens: serde_json::Map<String, Value> = tally
        .no_reasons
        .iter()
        .map(|(code, (_, tokens))| (code.clone(), json!(tokens)))
        .collect();
    let reason_tokens: serde_json::Map<String, Value> = tally
        .reasons
        .iter()
        .map(|(code, (_, tokens))| (code.clone(), json!(tokens)))
        .collect();
    let counts = |slots: &[u64; 3]| json!({"yes": slots[0], "no": slots[1], "undecided": slots[2]});
    let token_total = tally.tokens.iter().fold(0u64, |a, t| a.saturating_add(*t));
    let counts_by_row: Vec<u64> = input.entries.iter().map(|e| e.count).collect();
    let queries_summary = (!query_runs.is_empty())
        .then(|| screen_query::summary_json(&query_runs, &interned, &counts_by_row));
    let mut body = json!({
        "pangloss": env!("CARGO_PKG_VERSION"),
        "fstBuildId": crate::build_info::embedded_build_info(),
        "grammar": {"fingerprint": fingerprint},
        "morphemes": morphemes,
        "guessRoots": guess_roots,
        "budgets": {
            "build": {"bytes": build_bytes, "steps": build_steps},
            "screen": {
                "maxDstates": caps.max_dstates,
                "maxTuples": caps.max_tuples,
                "maxBytes": caps.max_bytes,
            },
        },
        "build": build_json(&refusal),
        "grammarWarnings": {
            "count": warnings.len(),
            "listed": warnings.iter().take(MAX_LISTED_WARNINGS).collect::<Vec<_>>(),
            "truncated": warnings.len() > MAX_LISTED_WARNINGS,
        },
        "loadSeconds": load_seconds,
        "buildSeconds": build_seconds,
        "runSeconds": run_seconds,
        "wordforms": {
            "rows": input.entries.len(),
            "distinct": distinct.len(),
            "blankLinesSkipped": input.blank_lines,
        },
        "counts": counts(&tally.rows),
        "tokenCounts": {
            "yes": tally.tokens[0],
            "no": tally.tokens[1],
            "undecided": tally.tokens[2],
            "total": token_total,
        },
        "noByReason": no_reasons,
        "noTokensByReason": no_reason_tokens,
        "undecidedByReason": reasons,
        "undecidedTokensByReason": reason_tokens,
        "screen": stats.map(|s| json!({
            "dstates": s.dstates,
            "tuples": s.tuples,
            "bytes": s.bytes,
            "flushes": s.flushes,
            "prunedTuples": s.pruned_tuples,
        })),
    });
    if let (Some(queries), Some(object)) = (queries_summary, body.as_object_mut()) {
        let refused = query_runs.iter().filter(|run| run.refused()).count();
        object.insert("queries".to_string(), queries);
        object.insert("queriesRefused".to_string(), json!(refused));
        object.insert(
            "wholeCorpus".to_string(),
            json!(refused > 0 || refusal.is_some()),
        );
    }
    let summary = crate::formats::stamp(body, SCREEN, &[]);
    let mut file = create(summary_path, "write summary")?;
    serde_json::to_writer_pretty(&mut file, &summary).map_err(|e| e.to_string())?;
    file.write_all(b"\n")
        .map_err(|e| cli_error::typed("output_unwritable", format!("write summary: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_lines_parse_counts_blank_lines_and_a_bom() {
        let text = "\u{feff}kat\t3\n\nmbwa\nkati\t0\r\n";
        let input = parse_input(text, "w.tsv").unwrap();
        let got: Vec<(usize, &str, u64)> = input
            .entries
            .iter()
            .map(|e| (e.index, e.wordform.as_str(), e.count))
            .collect();
        assert_eq!(got, vec![(0, "kat", 3), (2, "mbwa", 1), (3, "kati", 0)]);
        assert_eq!(input.blank_lines, 1);
    }

    #[test]
    fn a_bad_count_names_its_line() {
        let error = parse_input("kat\t3\nmbwa\tmany\n", "w.tsv").unwrap_err();
        assert!(error.contains("w.tsv line 2"), "{error}");
        assert!(parse_input("a\t1\t2\n", "w.tsv").is_err());
        assert!(parse_input("\n\n", "w.tsv").is_err());
    }

    #[test]
    fn construct_codes_are_slugs() {
        assert_eq!(
            construct_code("phonology rules"),
            "construct.phonology-rules"
        );
        assert_eq!(
            construct_code("class Modify without feature lanes"),
            "construct.class-modify-without-feature-lanes"
        );
    }

    fn grammar() -> Grammar {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("grammar.xml");
        std::fs::write(
            &path,
            include_str!("../tests/screen_guess_roots_grammar.xml"),
        )
        .unwrap();
        let loaded = crate::load_grammar_impl(
            path.to_str().unwrap(),
            false,
            crate::StatsIdentityRequest::None,
        )
        .map_err(|e| e.into_command_error())
        .unwrap();
        std::sync::Arc::try_unwrap(loaded.grammar)
            .unwrap_or_else(|_| panic!("the loader hands over the only reference"))
    }

    #[test]
    fn a_grammar_that_guesses_roots_is_undecided_for_every_wordform_never_no() {
        let mut g = grammar();
        assert!(
            guess_roots_refusal(&g).is_none(),
            "HC XML cannot guess roots"
        );
        g.guess_roots = true;
        let mut meter = BuildMeter::default_limits();
        let (analyzer, refusal) = analyzer_or_refusal(&g, &mut meter);
        assert!(
            analyzer.is_none(),
            "no cascade is built for a guess-roots grammar"
        );
        let (code, _) = refusal.clone().expect("guess roots refuses");
        assert_eq!(code, "construct.guess-roots");
        let build = build_json(&refusal);
        assert_eq!(build["status"], "refused");
        assert_eq!(build["reason"], "construct.guess-roots");
        let mut answerer = Answerer::Refused(code.clone());
        for word in ["kat", "zzz", "tak"] {
            assert_eq!(
                answerer.answer(word),
                (Verdict::Undecided, Some(code.clone()))
            );
        }
    }

    #[test]
    fn guess_false_lets_a_guess_roots_grammar_build_and_the_summary_records_it() {
        let mut g = grammar();
        g.guess_roots = true;
        let mut meter = BuildMeter::default_limits();
        assert!(
            analyzer_or_refusal(&g, &mut meter).1.is_some(),
            "no flag: refused"
        );
        let recorded = apply_guess_flag(&mut g, None);
        assert_eq!(recorded, json!({"effective": true, "source": "project"}));
        let recorded = apply_guess_flag(&mut g, Some(false));
        assert_eq!(recorded, json!({"effective": false, "source": "flag"}));
        let mut meter = BuildMeter::default_limits();
        let (analyzer, refusal) = analyzer_or_refusal(&g, &mut meter);
        assert!(refusal.is_none(), "{refusal:?}");
        assert!(analyzer.is_some(), "the cascade is built");
        let recorded = apply_guess_flag(&mut g, Some(true));
        assert_eq!(recorded, json!({"effective": true, "source": "flag"}));
        let mut meter = BuildMeter::default_limits();
        assert!(
            analyzer_or_refusal(&g, &mut meter).1.is_some(),
            "--guess refuses"
        );
    }

    /// A GuessRoots-on project with a lexical pattern: with guessing on HC parses `gad` through a guessed root and the screen is refused; with `--guess=false` the screen builds, and every `no` is a word HC parses to nothing with guessing off (#734).
    #[test]
    fn a_no_under_guess_false_is_never_a_word_hc_parses_with_guessing_off() {
        use pg_parse::{Morpher, ParseOptions};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("grammar.xml");
        std::fs::write(
            &path,
            include_str!("../tests/screen_guess_pattern_grammar.xml"),
        )
        .unwrap();
        let loaded = crate::load_grammar_impl(
            path.to_str().unwrap(),
            false,
            crate::StatsIdentityRequest::None,
        )
        .map_err(|e| e.into_command_error())
        .unwrap();
        let mut g = loaded.grammar;
        std::sync::Arc::get_mut(&mut g)
            .expect("the loader hands over the only reference")
            .guess_roots = true;
        let guessing = Morpher::new(g.clone(), usize::MAX);
        assert!(!guessing.lexical_patterns().is_empty());
        let words = ["ga", "gad", "gag", "dad", "ddd", "gagd", "a", "da", "agd"];
        let guessed: Vec<&str> = words
            .iter()
            .copied()
            .filter(|w| {
                !guessing
                    .parse_word_opts(w, &guessing.project_parse_options())
                    .analyses
                    .is_empty()
            })
            .collect();
        let off_opts = ParseOptions::default().with_guess_root(false);
        let only_guessed: Vec<&str> = guessed
            .iter()
            .copied()
            .filter(|w| guessing.parse_word_opts(w, &off_opts).analyses.is_empty())
            .collect();
        assert!(
            !only_guessed.is_empty(),
            "control: some word parses only through a guessed root"
        );
        let mut meter = BuildMeter::default_limits();
        assert!(analyzer_or_refusal(&g, &mut meter).1.is_some());

        // the cascade has no node for a lexical-pattern root, so such a grammar is refused (undecided, never no) even with guessing off
        drop(guessing);
        let mut g = std::sync::Arc::try_unwrap(g)
            .unwrap_or_else(|_| panic!("the pattern grammar has one owner left"));
        apply_guess_flag(&mut g, Some(false));
        let mut meter = BuildMeter::default_limits();
        let (analyzer, refusal) = analyzer_or_refusal(&g, &mut meter);
        assert!(analyzer.is_none());
        assert_eq!(
            refusal.expect("a pattern root is refused").0,
            "construct.root-natural-class-node"
        );

        // without a pattern guessing finds nothing, so the guess-roots project screens under --guess=false and a no is a word HC rejects with guessing on or off
        let mut g = grammar();
        g.guess_roots = true;
        apply_guess_flag(&mut g, Some(false));
        let mut meter = BuildMeter::default_limits();
        let (analyzer, refusal) = analyzer_or_refusal(&g, &mut meter);
        assert!(refusal.is_none(), "{refusal:?}");
        let analyzer = analyzer.unwrap();
        let reduced = analyzer.layers().screen_layers(ReduceCaps::default());
        let refs = reduced.refs();
        let g = std::sync::Arc::new(g);
        let mut answerer = Answerer::Screen {
            grammar: &g,
            analyzer: &analyzer,
            screen: Box::new(Screen::new(&refs, ScreenCaps::default())),
            back: None,
        };
        let off = Morpher::new(g.clone(), usize::MAX).with_guess_roots(false);
        let on = Morpher::new(g.clone(), usize::MAX).with_guess_roots(true);
        let words = ["kat", "tak", "zzz", "ka", "katk", "a"];
        let mut nos = 0;
        for word in words {
            let (verdict, _) = answerer.answer(word);
            if verdict == Verdict::No {
                nos += 1;
                assert!(
                    off.parse_word_opts(word, &off.project_parse_options())
                        .analyses
                        .is_empty(),
                    "{word}: screen no, HC parses with guessing off"
                );
                assert!(
                    on.parse_word_opts(word, &on.project_parse_options())
                        .analyses
                        .is_empty(),
                    "{word}: screen no, HC parses with guessing on"
                );
            }
        }
        assert!(nos > 0, "the screen answered no for some word");
    }

    #[test]
    fn answers_past_the_budget_are_undecided_with_a_code_never_no() {
        let g = grammar();
        let mut meter = BuildMeter::default_limits();
        let (analyzer, _) = analyzer_or_refusal(&g, &mut meter);
        let analyzer = analyzer.expect("the grammar builds");
        let reduced = analyzer.layers().screen_layers(ReduceCaps::default());
        let refs = reduced.refs();
        let screen = Screen::new(&refs, ScreenCaps::default());
        let mut answerer = Answerer::Screen {
            grammar: &g,
            analyzer: &analyzer,
            screen: Box::new(screen),
            back: None,
        };
        let spec = |name: &str| QuerySpec {
            name: name.to_string(),
            objects: vec![pg_foma::cascade_intersect::query::QueryObject {
                kind: "root".to_string(),
                id: Some("le1".to_string()),
                may_be_absent: false,
            }],
        };
        let specs = vec![spec("a"), spec("b")];
        let resolved: Vec<ResolvedQuery> = specs
            .iter()
            .map(|s| resolve(&g, &analyzer.layers().phonology, s))
            .collect();
        let entries: Vec<Entry> = ["kat", "tak"]
            .iter()
            .enumerate()
            .map(|(index, w)| Entry {
                index,
                wordform: w.to_string(),
                count: 1,
            })
            .collect();
        let mut reasons = Reasons::default();
        // room for exactly one query's answers
        let one_query = 2 * std::mem::size_of::<(Cell, Option<u32>)>() as u64;
        let runs = run_queries(
            &specs,
            resolved,
            &mut answerer,
            Some((&analyzer, &reduced)),
            &entries,
            &mut reasons,
            one_query,
        );
        assert!(runs[0].refusal.is_none());
        assert_eq!(runs[1].refusal, Some(screen_query::CELLS_BUDGET));
        for row in 0..2 {
            let (cell, reason) = runs[1].cell(row);
            assert_eq!(cell, Cell::Undecided);
            assert_eq!(reasons.code(reason.unwrap()), screen_query::CELLS_BUDGET);
        }
    }
}
