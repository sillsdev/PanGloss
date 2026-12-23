//! Speller 1.0 measurement (#1059): typo recall, latency, incomplete and screen rejection rate per grammar, counts and timings only.

use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Instant;

use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

#[path = "speller_measure/config.rs"]
mod config;
#[path = "speller_measure/doc.rs"]
mod doc;
#[path = "speller_measure/report.rs"]
mod report;
#[cfg(test)]
#[path = "speller_measure/tests.rs"]
mod tests;
#[path = "speller_measure/typos.rs"]
mod typos;

use config::{
    build_counts_doc, choose_mixed_edits, counts_info, counts_weight_variants, edit_shares_info,
    edit_tiers, read_types, split_types, validate_counts_weights, validate_mixed_e1_pct, Config,
    Part, Rng, DEFAULT_WEIGHTS,
};
use doc::{close_document_stats, drive_document_stats, read_doc_jsonl, DocEntry};
use report::{load_one_minute, out_dir, pct, render, screen_works};
use typos::{
    default_layout, is_word_text, keyboard_pool, osa, own_swaps, real_typos_from_env,
    sound_neighbour_swaps, uniform_pool, units, RealTypo, Stream, SubstitutionPool, Typist,
    REAL_TYPO_LANG,
};

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");
/// The #919 budgets in milliseconds: edit 1 p50 and edit 2 p50.
const BUDGET_E1_MS: f64 = 300.0;
const BUDGET_E2_MS: f64 = 1000.0;
/// Suggestions asked for; top-5 recall needs at least 5.
const MAX_SUGGESTIONS: u64 = 10;

fn unescape(s: &str) -> Option<String> {
    let s = s
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    (!s.contains('&')).then_some(s)
}

/// Candidate words from a project file: wordform and text-run tokens first (inflected, corpus), then stem and allomorph forms. Returned in NFC, deduplicated, never written anywhere.
fn project_words(path: &Path) -> (Vec<String>, Vec<String>) {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read project: {e}"));
    let (mut corpus, mut stems) = (Vec::new(), Vec::new());
    let mut class = String::new();
    let mut in_form = false;
    let mut ws_count: std::collections::HashMap<String, usize> = Default::default();
    let mut forms: Vec<(String, String, bool)> = Vec::new();
    let mut runs: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("<rt class=\"") {
            class = rest.split('"').next().unwrap_or("").to_string();
            in_form = false;
        } else if line == "<Form>" {
            in_form = true;
        } else if line == "</Form>" {
            in_form = false;
        } else if in_form && line.starts_with("<AUni ws=\"") {
            let ws = line["<AUni ws=\"".len()..].split('"').next().unwrap_or("");
            if let (Some(a), Some(b)) = (line.find('>'), line.rfind("</AUni>")) {
                *ws_count.entry(ws.to_string()).or_default() += 1;
                forms.push((
                    ws.to_string(),
                    line[a + 1..b].to_string(),
                    class == "WfiWordform",
                ));
            }
        } else if line.starts_with("<Run ") {
            if let (Some(a), Some(b)) = (line.find("ws=\""), line.rfind("</Run>")) {
                let ws = line[a + 4..].split('"').next().unwrap_or("").to_string();
                if let Some(gt) = line[..b].rfind('>') {
                    runs.push((ws, line[gt + 1..b].to_string()));
                }
            }
        }
    }
    let Some(vern) = ws_count.into_iter().max_by_key(|(_, n)| *n).map(|(w, _)| w) else {
        return (corpus, stems);
    };
    for (ws, form, wordform) in forms {
        if ws == vern {
            if let Some(f) = unescape(&form) {
                (if wordform { &mut corpus } else { &mut stems }).push(f);
            }
        }
    }
    for (ws, run) in runs {
        if ws == vern {
            for tok in run.split_whitespace() {
                if let Some(t) = unescape(tok.trim_matches(|c: char| !c.is_alphanumeric())) {
                    corpus.push(t);
                }
            }
        }
    }
    (corpus, stems)
}

fn words_file(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("read words file: {e}"))
        .lines()
        .filter_map(|l| l.split('\t').next())
        .filter(|w| *w != "form" && !w.is_empty())
        .map(str::to_string)
        .collect()
}

struct Serve {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
    has_document_stats: bool,
}

impl Serve {
    fn start(project: &Path) -> Serve {
        let bin = std::env::var("SPELLER_MEASURE_BIN").unwrap_or_else(|_| BIN.to_string());
        let mut child = Command::new(bin)
            .args(["serve", "--project"])
            .arg(project)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn pangloss serve");
        let stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut ready = String::new();
        stdout.read_line(&mut ready).unwrap();
        let v: Value = serde_json::from_str(&ready).unwrap_or_else(|_| panic!("ready line"));
        assert_eq!(v["type"], "ready", "serve did not start: {}", v["code"]);
        let has_document_stats = v["capabilities"]
            .as_array()
            .is_some_and(|caps| caps.iter().any(|c| c == "documentStats"));
        let mut serve = Serve {
            child,
            stdin,
            stdout,
            next_id: 0,
            has_document_stats,
        };
        // A suggest never waits for the background build; a `screen` request does.
        serve.ask(json!({"op": "screen", "words": ["a"]}));
        serve
    }

    fn ask(&mut self, mut req: Value) -> Value {
        self.next_id += 1;
        req["id"] = json!(self.next_id.to_string());
        writeln!(self.stdin, "{req}").unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).expect("serve answers JSON")
    }

    fn accepted(&mut self, words: &[String]) -> Vec<bool> {
        let checks: Vec<Value> = words.iter().map(|w| json!({"word": w})).collect();
        let a = self.ask(json!({"op":"check","checks":checks,"casePolicy":"exact"}));
        a["results"]
            .as_array()
            .unwrap_or_else(|| panic!("check refused: {}", a["code"]))
            .iter()
            .map(|r| r["status"] == "accepted")
            .collect()
    }
}

impl Drop for Serve {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One typo's outcome for an arm: its index, top-1 and top-5 hits and latency in ms.
type PerTypo = (usize, bool, bool, f64);

#[derive(Default)]
struct Tier {
    n: usize,
    top1: usize,
    top5: usize,
    /// Sum of the 1-based rank of the target over the requests that returned it, and how many did.
    rank_sum: usize,
    ranked: usize,
    latencies_ms: Vec<f64>,
    deadline: usize,
    /// Requests that stopped on `work_limit`: the `maxCandidates` bound, or a `costTable` pool at its cap.
    work_cap: usize,
    /// Sum of `candidatesMade`, the edits a costed search generated and priced.
    made: u64,
    /// Per typo, in the order asked: its index, top-1 and top-5 hits and latency, for paired differences between arms.
    per_typo: Vec<PerTypo>,
    more_behind: usize,
    skipped: usize,
    /// Requests that answered with no suggestion at all.
    no_answer: usize,
    tried: u64,
    screened_out: u64,
    verified: u64,
    /// Top-5 hits by the tier that found the word: `kind` and `edits`, such as `edit-1` or `phonetic-2`.
    found_by: std::collections::BTreeMap<String, usize>,
    screen_used: usize,
    screen_refused: usize,
    unavailable_at: Vec<usize>,
    edits_applied_min: u64,
    /// Words the stream had no applicable change for, so no typo was made.
    no_swap: usize,
    /// Per error tag: requests, top-1 and top-5 hits (real stream only).
    by_tag: std::collections::BTreeMap<String, [usize; 3]>,
}

impl Tier {
    fn new() -> Self {
        Tier {
            edits_applied_min: u64::MAX,
            ..Default::default()
        }
    }
}

/// Mixed 1-edit and 2-edit evaluation, every request asking `maxEdits=2` (#1384).
struct MixedTiers {
    /// Configured E1 share for generated streams, or observed E1 share for `real`.
    e1_pct: f64,
    overall: Tier,
    e1_at_max2: Tier,
    e2_at_max2: Tier,
}

impl MixedTiers {
    fn new(e1_pct: f64) -> Self {
        MixedTiers {
            e1_pct,
            overall: Tier::new(),
            e1_at_max2: Tier::new(),
            e2_at_max2: Tier::new(),
        }
    }

    fn overall_label(&self) -> String {
        format!("mixed ({:.1}/{:.1})", self.e1_pct, 100.0 - self.e1_pct)
    }
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    sorted[(((sorted.len() - 1) as f64) * p).round() as usize]
}

struct GrammarRow {
    name: String,
    stream: Stream,
    /// True for the run with `phonetic: false`.
    baseline: bool,
    /// The `source` of the keyboard cost table the run sent; `None` for a run without one.
    table: Option<String>,
    /// For the counts arm, the weights file it ran with (`default` when none); `None` for a run without counts.
    counts: Option<String>,
    /// `unseen` or `seen` when the targets come from a split (#1389); empty otherwise.
    population: String,
    accepted_corpus: usize,
    accepted_stem: usize,
    e1: Tier,
    e2: Tier,
    mixed: Option<MixedTiers>,
    load_start: String,
    load_end: String,
}

/// One request's source: the correct word, a recorded misspelling when the stream replays one, and its error tag.
struct Case {
    original: String,
    recorded: Option<(String, String)>,
}

/// One way to ask for the same typo: the main run, the run without the phonetic tiers, or the run with a keyboard cost table. Arms run request by request on one typo, so they see the same load and the same words.
#[derive(Clone)]
struct Arm {
    baseline: bool,
    /// The `costTable` the arm sends and its `source`.
    table: Option<(Value, String)>,
    /// A counts document the arm's session loads before the first request (#1389).
    counts: Option<PathBuf>,
    /// A weights file the arm's requests name.
    weights: Option<PathBuf>,
    /// Whether this arm opens `documentStats` documents and passes `documentId` (#1339).
    use_document: bool,
}

/// Counts one answer into the tier of its arm; panics immediately on a `serve` error reply.
fn record(
    tier: &mut Tier,
    a: &Value,
    ms: f64,
    original: &str,
    tag: Option<&str>,
    typo_index: usize,
) {
    assert_ne!(
        a["type"], "error",
        "suggest returned error (code={}, message={})",
        a["code"], a["message"]
    );
    let Some(group) = a["results"].get(0) else {
        tier.skipped += 1;
        return;
    };
    tier.n += 1;
    tier.no_answer += usize::from(group["suggestions"].as_array().is_none_or(Vec::is_empty));
    tier.latencies_ms.push(ms);
    tier.screen_used += usize::from(a["screen"] == "used");
    tier.screen_refused += usize::from(a["screen"] == "refused");
    if a["screen"] == "building" {
        tier.unavailable_at.push(tier.n - 1);
    }
    tier.edits_applied_min = tier
        .edits_applied_min
        .min(a["maxEditsApplied"].as_u64().unwrap_or(0));
    let stopped_on_deadline = group["stopReason"] == "deadline";
    tier.deadline += usize::from(stopped_on_deadline);
    tier.work_cap += usize::from(group["stopReason"] == "work_limit");
    tier.made += group["candidatesMade"].as_u64().unwrap_or(0);
    tier.more_behind += usize::from(group["complete"] != true && !stopped_on_deadline);
    tier.tried += group["candidatesTried"].as_u64().unwrap_or(0);
    tier.screened_out += group["screenedOut"].as_u64().unwrap_or(0);
    tier.verified += group["verified"].as_u64().unwrap_or(0);
    let suggestions: Vec<&Value> = group["suggestions"]
        .as_array()
        .map(|s| s.iter().collect())
        .unwrap_or_default();
    let at = suggestions.iter().position(|x| {
        x["word"]
            .as_str()
            .is_some_and(|w| w.nfc().eq(original.nfc()))
    });
    if let Some(i) = at.filter(|i| *i < 5) {
        let s = suggestions[i];
        let key = format!(
            "{}-{}",
            s["kind"].as_str().unwrap_or("?"),
            s["edits"].as_u64().unwrap_or(0)
        );
        *tier.found_by.entry(key).or_default() += 1;
    }
    if let Some(i) = at {
        tier.rank_sum += i + 1;
        tier.ranked += 1;
    }
    tier.top1 += usize::from(at == Some(0));
    tier.top5 += usize::from(at.is_some_and(|i| i < 5));
    tier.per_typo
        .push((typo_index, at == Some(0), at.is_some_and(|i| i < 5), ms));
    if let Some(tag) = tag {
        let c = tier.by_tag.entry(tag.to_string()).or_default();
        c[0] += 1;
        c[1] += usize::from(at == Some(0));
        c[2] += usize::from(at.is_some_and(|i| i < 5));
    }
}

enum TypoOutcome {
    Typo(String),
    NoSwap,
    Skipped,
}

/// Draws or validates one typo at edit distance `edits` for `case`.
#[allow(clippy::too_many_arguments)]
fn make_case_typo(
    serve: &mut Serve,
    case: &Case,
    stream: Stream,
    typist: &Typist,
    edits: u64,
    rng: &mut Rng,
    alphabet: &[String],
    pool: SubstitutionPool,
) -> TypoOutcome {
    let chars = units(&case.original);
    for _ in 0..20 {
        let t: Vec<String> = match &case.recorded {
            Some((t, _)) => units(t),
            None => match typist.typo(stream, rng, &chars, edits, alphabet, pool) {
                Some(t) => t,
                None => return TypoOutcome::NoSwap,
            },
        };
        if !t.is_empty()
            && osa(&chars, &t) as u64 == edits
            && !serve.accepted(&[t.concat().nfc().collect()])[0]
        {
            return TypoOutcome::Typo(t.concat().nfc().collect::<String>());
        }
        if case.recorded.is_some() {
            break;
        }
    }
    TypoOutcome::Skipped
}

/// Builds a `suggest` request for `arm`, including `documentId` only when `arm.use_document` is true.
fn build_suggest_request(
    arm: &Arm,
    typo: &str,
    max_edits: u64,
    cfg: &Config,
    doc_id: Option<&str>,
) -> Value {
    let mut req = json!({
        "op": "suggest",
        "word": typo,
        "maxEdits": max_edits,
        "timeoutMs": cfg.timeout_ms,
        "maxSuggestions": MAX_SUGGESTIONS,
    });
    if arm.baseline {
        req["phonetic"] = json!(false);
    }
    if cfg.max_candidates != 0 {
        req["maxCandidates"] = json!(cfg.max_candidates);
    }
    if let Some((table, _)) = &arm.table {
        req["costTable"] = table.clone();
    }
    if let Some(weights) = &arm.weights {
        req["suggestWeightsPath"] = json!(weights.to_string_lossy());
    }
    if arm.use_document {
        if let Some(id) = doc_id {
            req["documentId"] = json!(id);
        }
    }
    req
}

/// Sends one `suggest` request to `arm_serve` and returns `(response, elapsed_ms)`.
fn ask_arm(
    arm_serve: &mut Serve,
    arm: &Arm,
    typo: &str,
    max_edits: u64,
    cfg: &Config,
    doc_id: Option<&str>,
) -> (Value, f64) {
    let req = build_suggest_request(arm, typo, max_edits, cfg, doc_id);
    let started = Instant::now();
    let a = arm_serve.ask(req);
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    (a, ms)
}

/// Accumulates one batch of `cases` into existing `tiers` for each arm, optionally scoped to `doc_id`.
#[allow(clippy::too_many_arguments)]
fn run_tier_into(
    serve: &mut Serve,
    arm_serves: &mut [Serve],
    cases: &[Case],
    stream: Stream,
    typist: &Typist,
    edits: u64,
    arms: &[Arm],
    cfg: &Config,
    rng: &mut Rng,
    alphabet: &[String],
    pool: SubstitutionPool,
    doc_id: Option<&str>,
    tiers: &mut [Tier],
    asked: &mut usize,
) {
    for case in cases {
        let tag = case.recorded.as_ref().map(|(_, t)| t.clone());
        let typo = match make_case_typo(serve, case, stream, typist, edits, rng, alphabet, pool) {
            TypoOutcome::Typo(t) => t,
            TypoOutcome::NoSwap => {
                tiers.iter_mut().for_each(|t| t.no_swap += 1);
                continue;
            }
            TypoOutcome::Skipped => continue,
        };
        // The arms alternate who goes first, so load drift and warm-up fall on both equally.
        *asked += 1;
        if (*asked).is_multiple_of(250) {
            println!(
                "progress: {} edits {edits}: {} typos asked",
                stream.name(),
                *asked
            );
        }
        let mut order: Vec<usize> = (0..arms.len()).collect();
        order.rotate_left(*asked % arms.len());
        for i in order {
            let (a, ms) = ask_arm(&mut arm_serves[i], &arms[i], &typo, edits, cfg, doc_id);
            if arms[i].use_document && doc_id.is_some() {
                assert_eq!(
                    a["documentCoverage"], "complete",
                    "suggest did not report complete coverage for {doc_id:?}"
                );
            }
            record(
                &mut tiers[i],
                &a,
                ms,
                &case.original,
                tag.as_deref(),
                *asked,
            );
        }
    }
}

/// One tier per arm. Every typo is asked once per arm, in arm order, before the next typo is made.
#[allow(clippy::too_many_arguments)]
fn run_tier(
    serve: &mut Serve,
    arm_serves: &mut [Serve],
    cases: &[Case],
    stream: Stream,
    typist: &Typist,
    edits: u64,
    arms: &[Arm],
    cfg: &Config,
    rng: &mut Rng,
    alphabet: &[String],
    pool: SubstitutionPool,
) -> Vec<Tier> {
    let mut tiers: Vec<Tier> = arms.iter().map(|_| Tier::new()).collect();
    let mut asked = 0;
    run_tier_into(
        serve, arm_serves, cases, stream, typist, edits, arms, cfg, rng, alphabet, pool, None,
        &mut tiers, &mut asked,
    );
    for tier in &mut tiers {
        tier.latencies_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    }
    tiers
}

/// Accumulates mixed 1- and 2-edit typos into existing `mixed` slices, optionally scoped to `doc_id` (#1384).
#[allow(clippy::too_many_arguments)]
fn run_mixed_tier_into(
    serve: &mut Serve,
    arm_serves: &mut [Serve],
    cases: &[Case],
    stream: Stream,
    typist: &Typist,
    arms: &[Arm],
    cfg: &Config,
    rng: &mut Rng,
    alphabet: &[String],
    pool: SubstitutionPool,
    doc_id: Option<&str>,
    mixed: &mut [MixedTiers],
    asked: &mut usize,
) {
    for case in cases {
        let tag = case.recorded.as_ref().map(|(_, t)| t.clone());
        let (true_edits, typo) = match &case.recorded {
            Some((t, _)) => {
                let d = osa(&units(&case.original), &units(t)) as u64;
                if d != 1 && d != 2 {
                    continue;
                }
                let cand: String = t.nfc().collect();
                if cand.is_empty() || serve.accepted(std::slice::from_ref(&cand))[0] {
                    continue;
                }
                (d, cand)
            }
            None => {
                let target_edits = choose_mixed_edits(rng, cfg.mixed_e1_pct);
                match make_case_typo(
                    serve,
                    case,
                    stream,
                    typist,
                    target_edits,
                    rng,
                    alphabet,
                    pool,
                ) {
                    TypoOutcome::Typo(t) => (target_edits, t),
                    TypoOutcome::NoSwap => {
                        for m in mixed.iter_mut() {
                            m.overall.no_swap += 1;
                            if target_edits == 1 {
                                m.e1_at_max2.no_swap += 1;
                            } else {
                                m.e2_at_max2.no_swap += 1;
                            }
                        }
                        continue;
                    }
                    TypoOutcome::Skipped => continue,
                }
            }
        };
        *asked += 1;
        if (*asked).is_multiple_of(250) {
            println!("progress: {} mixed: {} typos asked", stream.name(), *asked);
        }
        let mut order: Vec<usize> = (0..arms.len()).collect();
        order.rotate_left(*asked % arms.len());
        for i in order {
            let (a, ms) = ask_arm(&mut arm_serves[i], &arms[i], &typo, 2, cfg, doc_id);
            if arms[i].use_document && doc_id.is_some() {
                assert_eq!(
                    a["documentCoverage"], "complete",
                    "suggest did not report complete coverage for {doc_id:?}"
                );
            }
            record(
                &mut mixed[i].overall,
                &a,
                ms,
                &case.original,
                tag.as_deref(),
                *asked,
            );
            let sub = if true_edits == 1 {
                &mut mixed[i].e1_at_max2
            } else {
                &mut mixed[i].e2_at_max2
            };
            record(sub, &a, ms, &case.original, tag.as_deref(), *asked);
        }
    }
}

/// Mixed 1-edit and 2-edit typos asked at `maxEdits=2` across all arms, partitioned deterministically per target (#1384).
#[allow(clippy::too_many_arguments)]
fn run_mixed_tier(
    serve: &mut Serve,
    arm_serves: &mut [Serve],
    cases: &[Case],
    stream: Stream,
    typist: &Typist,
    arms: &[Arm],
    cfg: &Config,
    rng: &mut Rng,
    alphabet: &[String],
    pool: SubstitutionPool,
) -> Vec<MixedTiers> {
    let mut mixed: Vec<MixedTiers> = arms
        .iter()
        .map(|_| MixedTiers::new(cfg.mixed_e1_pct))
        .collect();
    let mut asked = 0;
    run_mixed_tier_into(
        serve, arm_serves, cases, stream, typist, arms, cfg, rng, alphabet, pool, None, &mut mixed,
        &mut asked,
    );
    for m in &mut mixed {
        for t in [&mut m.overall, &mut m.e1_at_max2, &mut m.e2_at_max2] {
            t.latencies_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
        }
        if stream == Stream::Real && m.overall.n > 0 {
            m.e1_pct = 100.0 * m.e1_at_max2.n as f64 / m.overall.n as f64;
        }
    }
    mixed
}

/// The keyboard cost table for the layout the `keyboard` stream types on, built by `pg-keyboard`, and its `source`. `None` for Tamil99: no Tamil99 table exists yet, so a `tam` grammar has no table arm (the stream's typist is independent of the builder either way).
fn keyboard_table(cfg: &Config, lang: &str) -> Option<(Value, String)> {
    let layout = match cfg
        .keyboard
        .as_deref()
        .unwrap_or_else(|| default_layout(lang))
    {
        "qwerty" => "en-windows".to_string(),
        "azerty" => "fr-windows".to_string(),
        "se" => pg_keyboard::layout_for_language("se")?.id,
        _ => return None,
    };
    let table =
        pg_keyboard::build_cost_table(&pg_keyboard::layout(&layout).expect("embedded layout"));
    let source = table.source.clone();
    Some((serde_json::to_value(table).unwrap(), source))
}

/// The label for an optional weights file: its basename, or `DEFAULT_WEIGHTS`.
fn weights_label(w: Option<&Path>) -> String {
    w.and_then(Path::file_name)
        .map_or(DEFAULT_WEIGHTS.to_string(), |f| f.to_string_lossy().into())
}
/// Probes a `serve` session with optional weights and table using `"a"` so malformed inputs fail before sampling or scoring.
fn probe_suggest_options(
    serve: &mut Serve,
    weights: Option<&Path>,
    table: Option<&Value>,
    context: &str,
) {
    let mut req = json!({"op":"suggest","word":"a","maxEdits":1,"timeoutMs":10000});
    if let Some(t) = table {
        req["costTable"] = t.clone();
    }
    if let Some(w) = weights {
        req["suggestWeightsPath"] = json!(w.to_string_lossy());
    }
    let resp = serve.ask(req);
    assert!(
        resp["type"] != "error" && resp["results"].get(0).is_some(),
        "{context} (code={}, message={})",
        resp["code"],
        resp["message"]
    );
}

struct SelectedDoc {
    doc_id: String,
    text: String,
    targets: Vec<String>,
    slice: Option<String>,
}

struct DocSelection {
    groups: Vec<(String, Vec<SelectedDoc>)>,
    accepted: Vec<(String, bool)>,
}

/// Selects accepted target words per document from `path` up to `cfg.accepted_words`, preserving deterministic `rng` order.
fn select_doc_groups(
    name: &str,
    path: &Path,
    serve: &mut Serve,
    cfg: &Config,
    real_only_targets: Option<&HashSet<String>>,
    rng: &mut Rng,
) -> DocSelection {
    let mut entries: Vec<DocEntry> = read_doc_jsonl(path).unwrap_or_else(|e| panic!("{name}: {e}"));
    for i in (1..entries.len()).rev() {
        entries.swap(i, rng.below(i + 1));
    }
    let mut selected = Vec::new();
    let mut accepted = Vec::new();
    for entry in entries {
        if accepted.len() >= cfg.accepted_words {
            break;
        }
        let mut seen = HashSet::new();
        let mut cands: Vec<String> = entry
            .targets
            .into_iter()
            .filter(|w| (cfg.min_len..=cfg.max_len).contains(&units(w).len()) && is_word_text(w))
            .filter(|w| real_only_targets.is_none_or(|set| set.contains(w)))
            .filter(|w| seen.insert(w.clone()))
            .collect();
        for i in (1..cands.len()).rev() {
            cands.swap(i, rng.below(i + 1));
        }
        let mut got = Vec::new();
        for batch in cands.chunks(64) {
            if accepted.len() + got.len() >= cfg.accepted_words {
                break;
            }
            for (w, ok) in batch.iter().zip(serve.accepted(batch)) {
                if ok && accepted.len() + got.len() < cfg.accepted_words {
                    got.push(w.clone());
                }
            }
        }
        if !got.is_empty() {
            accepted.extend(got.iter().map(|w| (w.clone(), true)));
            selected.push(SelectedDoc {
                doc_id: entry.doc_id,
                text: entry.text,
                targets: got,
                slice: entry.slice,
            });
        }
    }
    assert!(
        !selected.is_empty(),
        "{name}: doc JSONL {} yielded 0 accepted targets",
        path.display()
    );
    let any_sliced = selected.iter().any(|d| d.slice.is_some());
    let groups = if any_sliced {
        let mut by_slice: BTreeMap<String, Vec<SelectedDoc>> = BTreeMap::new();
        for d in selected {
            let key = d.slice.as_deref().unwrap_or("unsliced").to_string();
            by_slice.entry(key).or_default().push(d);
        }
        by_slice.into_iter().collect()
    } else {
        vec![(String::new(), selected)]
    };
    DocSelection { groups, accepted }
}

/// Filters `real` misspellings to targets inside `doc`, deterministically shuffled and capped at `remaining_cap`.
fn doc_real_cases(
    doc: &SelectedDoc,
    real: Option<&[RealTypo]>,
    cfg: &Config,
    rng: &mut Rng,
    remaining_cap: usize,
) -> Vec<Case> {
    let Some(list) = real else {
        return Vec::new();
    };
    if remaining_cap == 0 {
        return Vec::new();
    }
    let targets: HashSet<&str> = doc.targets.iter().map(String::as_str).collect();
    let mut seen_pairs = HashSet::new();
    let mut pairs: Vec<&RealTypo> = list
        .iter()
        .filter(|r| (cfg.min_len..=cfg.max_len).contains(&units(&r.correct).len()))
        .filter(|r| {
            let nfc: String = r.correct.nfc().collect();
            targets.contains(nfc.as_str())
        })
        .filter(|r| seen_pairs.insert((r.typo.clone(), r.correct.clone())))
        .collect();
    for i in (1..pairs.len()).rev() {
        pairs.swap(i, rng.below(i + 1));
    }
    pairs.truncate(remaining_cap);
    pairs
        .into_iter()
        .map(|r| Case {
            original: r.correct.nfc().collect(),
            recorded: Some((r.typo.clone(), r.tag.clone())),
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn push_arm_rows(
    rows: &mut Vec<GrammarRow>,
    name: &str,
    stream: Stream,
    population: &str,
    arms: &[Arm],
    e1s: Vec<Tier>,
    e2s: Vec<Tier>,
    mixeds: Vec<Option<MixedTiers>>,
    accepted_corpus: usize,
    accepted_stem: usize,
    load_start: &str,
) {
    for (((arm, e1), e2), mixed) in arms.iter().zip(e1s).zip(e2s).zip(mixeds) {
        for (label, t) in [("E1", &e1), ("E2", &e2)] {
            println!(
                "{name} {} {label}: screen unavailable {} of {} at request positions {:?}",
                stream.label(),
                t.unavailable_at.len(),
                t.n,
                t.unavailable_at
                    .iter()
                    .take(5)
                    .chain(t.unavailable_at.iter().rev().take(2))
                    .collect::<Vec<_>>()
            );
        }
        rows.push(GrammarRow {
            name: name.to_string(),
            stream,
            baseline: arm.baseline,
            table: arm.table.as_ref().map(|(_, source)| source.clone()),
            counts: (arm.counts.is_some() || arm.use_document).then(|| {
                arm.weights
                    .as_ref()
                    .and_then(|w| w.file_name())
                    .map_or(DEFAULT_WEIGHTS.to_string(), |f| {
                        format!("weights {}", f.to_string_lossy())
                    })
            }),
            population: population.to_string(),
            accepted_corpus,
            accepted_stem,
            e1,
            e2,
            mixed,
            load_start: load_start.to_string(),
            load_end: load_one_minute(),
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn measure(
    name: &str,
    project: &Path,
    words_path: Option<&Path>,
    cfg: &Config,
    pool: SubstitutionPool,
    streams: &[Stream],
    real: Option<&[RealTypo]>,
    lang: &str,
) -> Vec<GrammarRow> {
    validate_counts_weights(&cfg.counts);
    validate_mixed_e1_pct(cfg.mixed_e1_pct);
    let doc_jsonl_path = cfg.counts.doc_jsonl.path_for(name, lang);
    if !cfg.counts.weights.is_empty() {
        assert!(
            cfg.counts.split.is_some()
                || cfg.counts.counts_from.is_some()
                || doc_jsonl_path.is_some(),
            "{name}: SPELLER_MEASURE_WEIGHTS requires split, counts_from, or doc JSONL for this grammar"
        );
    }
    // The recorded list is North Sami: it makes no sense against another language's lexicon.
    let streams: Vec<Stream> = streams
        .iter()
        .copied()
        .filter(|s| *s != Stream::Real || (lang == REAL_TYPO_LANG && real.is_some()))
        .collect();
    let streams = &streams[..];
    let split = cfg
        .counts
        .split
        .as_ref()
        .map(|p| split_types(&read_types(p), &cfg.counts));
    let (mut corpus, mut stems) = if doc_jsonl_path.is_some() {
        (Vec::new(), Vec::new())
    } else {
        match (&split, words_path) {
            // Targets of a split come from its held-out words alone.
            (Some(_), _) => (Vec::new(), Vec::new()),
            (None, Some(p)) => (words_file(p), Vec::new()),
            (None, None) => project_words(project),
        }
    };
    let load_start = load_one_minute();
    let mut rng = Rng(cfg.seed);
    let mut serve = Serve::start(project);
    let probe_table = cfg
        .counts
        .counts_table
        .then(|| keyboard_table(cfg, lang).map(|(t, _)| t))
        .flatten();
    for w in &cfg.counts.weights {
        let label = weights_label(Some(w));
        probe_suggest_options(
            &mut serve,
            Some(w),
            probe_table.as_ref(),
            &format!("{name}: weights probe failed for {label}"),
        );
    }
    let mut accepted: Vec<(String, bool)> = Vec::new();
    // The accepted held-out words of each population, in the order drawn.
    let mut pools: Vec<(&str, Vec<String>)> = Vec::new();
    let mut doc_groups: Vec<(String, Vec<SelectedDoc>)> = Vec::new();
    if let Some(doc_path) = doc_jsonl_path {
        let real_only_targets: Option<HashSet<String>> = if streams == [Stream::Real] {
            real.map(|list| list.iter().map(|r| r.correct.nfc().collect()).collect())
        } else {
            None
        };
        let sel = select_doc_groups(
            name,
            doc_path,
            &mut serve,
            cfg,
            real_only_targets.as_ref(),
            &mut rng,
        );
        doc_groups = sel.groups;
        accepted = sel.accepted;
    } else {
        if let Some(s) = &split {
            for (label, list) in [("unseen", &s.unseen), ("seen", &s.seen)] {
                let mut cands: Vec<String> = list
                    .iter()
                    .filter(|w| {
                        (cfg.min_len..=cfg.max_len).contains(&units(w).len()) && is_word_text(w)
                    })
                    .cloned()
                    .collect();
                for i in (1..cands.len()).rev() {
                    cands.swap(i, rng.below(i + 1));
                }
                let mut got = Vec::new();
                for batch in cands.chunks(64) {
                    if got.len() >= cfg.accepted_words {
                        break;
                    }
                    for (w, ok) in batch.iter().zip(serve.accepted(batch)) {
                        if ok && got.len() < cfg.accepted_words {
                            got.push(w.clone());
                        }
                    }
                }
                accepted.extend(got.iter().map(|w| (w.clone(), true)));
                println!(
                    "{name}: split {label}: {} held-out words, {} drawn from them, {} accepted by the grammar",
                    list.len(),
                    cands.len(),
                    got.len()
                );
                pools.push((label, got));
            }
        }
        let mut seen = HashSet::new();
        for (list, is_corpus) in [(&mut corpus, true), (&mut stems, false)] {
            let mut cands: Vec<String> = list
                .drain(..)
                .map(|w| w.nfc().collect::<String>())
                .filter(|w| {
                    (cfg.min_len..=cfg.max_len).contains(&units(w).len()) && is_word_text(w)
                })
                .filter(|w| seen.insert(w.clone()))
                .collect();
            for i in (1..cands.len()).rev() {
                cands.swap(i, rng.below(i + 1));
            }
            for batch in cands.chunks(64) {
                if accepted.len() >= cfg.accepted_words {
                    break;
                }
                for (w, ok) in batch.iter().zip(serve.accepted(batch)) {
                    if ok && accepted.len() < cfg.accepted_words {
                        accepted.push((w.clone(), is_corpus));
                    }
                }
            }
        }
    }
    let mut alphabet: Vec<String> = accepted
        .iter()
        .flat_map(|(w, _)| units(w))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    alphabet.sort();
    let originals: Vec<String> = accepted.iter().map(|(w, _)| w.clone()).collect();
    if !originals.is_empty() && std::env::var("SPELLER_MEASURE_WARMUP").map_or(true, |v| v != "0") {
        let warm =
            serve.ask(json!({"op":"suggest","word":originals[0],"maxEdits":1,"timeoutMs":10000}));
        println!("{name}: warm-up screen state {}", warm["screen"]);
    }
    let typist = Typist {
        own: if streams.contains(&Stream::OwnPairs) {
            own_swaps(project)
        } else {
            Vec::new()
        },
        neighbours: sound_neighbour_swaps(),
        keyboard: keyboard_pool(cfg, lang),
    };
    let generated_of = |words: &[String]| -> Vec<Case> {
        words
            .iter()
            .map(|o| Case {
                original: o.clone(),
                recorded: None,
            })
            .collect()
    };
    // Recorded misspellings whose correct word passes `keep`; shuffled by the run's seed.
    let mut recorded_of = |keep: &dyn Fn(&str) -> bool, serve: &mut Serve| -> Vec<Case> {
        match (streams.contains(&Stream::Real), real) {
            (true, Some(list)) => {
                let mut seen_pairs = HashSet::new();
                let mut pairs: Vec<&RealTypo> = list
                    .iter()
                    .filter(|r| (cfg.min_len..=cfg.max_len).contains(&units(&r.correct).len()))
                    .filter(|r| keep(&r.correct))
                    .filter(|r| seen_pairs.insert((r.typo.clone(), r.correct.clone())))
                    .collect();
                for i in (1..pairs.len()).rev() {
                    pairs.swap(i, rng.below(i + 1));
                }
                let mut cases = Vec::new();
                for batch in pairs.chunks(64) {
                    if cases.len() >= cfg.accepted_words {
                        break;
                    }
                    let words: Vec<String> = batch.iter().map(|r| r.correct.clone()).collect();
                    for (r, ok) in batch.iter().zip(serve.accepted(&words)) {
                        if ok && cases.len() < cfg.accepted_words {
                            cases.push(Case {
                                original: r.correct.clone(),
                                recorded: Some((r.typo.clone(), r.tag.clone())),
                            });
                        }
                    }
                }
                cases
            }
            _ => Vec::new(),
        }
    };
    let record_edit_shares = |label: &str, recorded: &[Case]| {
        let tiers = edit_tiers(recorded);
        let total: usize = tiers.iter().sum();
        if total == 0 {
            return;
        }
        edit_shares_info().lock().unwrap().push(format!(
            "| {name} | {label} | {total} | {} ({}) | {} ({}) | {} ({}) |",
            tiers[0],
            pct(tiers[0], total),
            tiers[1],
            pct(tiers[1], total),
            tiers[2],
            pct(tiers[2], total)
        ));
    };
    // One population per row group: the whole sample, or the held-out words with and without a training token.
    let populations: Vec<(String, Vec<Case>, Vec<Case>)> = if doc_jsonl_path.is_some() {
        Vec::new()
    } else {
        match &split {
            None => {
                let recorded = recorded_of(&|_| true, &mut serve);
                record_edit_shares("all", &recorded);
                vec![(String::new(), generated_of(&originals), recorded)]
            }
            Some(s) => [("unseen", &s.unseen), ("seen", &s.seen)]
                .into_iter()
                .map(|(label, words)| {
                    let members: HashSet<&str> = words.iter().map(String::as_str).collect();
                    let recorded = recorded_of(&|w| members.contains(w), &mut serve);
                    let drawn = pools.iter().find(|(l, _)| *l == label).unwrap();
                    record_edit_shares(label, &recorded);
                    println!(
                        "{name}: split {label}: {} generated targets, {} recorded targets",
                        drawn.1.len(),
                        recorded.len()
                    );
                    (label.to_string(), generated_of(&drawn.1), recorded)
                })
                .collect(),
        }
    };
    // The `phonetic` request field exists only in an engine with the phonetic tiers; without it the baseline cannot be told from the main run, so it is skipped with a message and never fails.
    let baseline_ok = cfg.baseline
        && !originals.is_empty()
        && {
            let probe = serve.ask(
                json!({"op":"suggest","word":originals[0],"maxEdits":1,"timeoutMs":10000,"phonetic":false}),
            );
            if probe["results"].get(0).is_some() {
                true
            } else if probe["code"] == "bad_request" && probe.to_string().contains("phonetic") {
                println!("{name}: baseline skipped, this engine does not accept `phonetic: false` ({probe})");
                false
            } else {
                panic!("the phonetic: false probe failed for another reason: {probe}");
            }
        };
    // The counts document: a ready one, else counted by the binary under test from the training part of the split.
    let counts_doc: Option<PathBuf> = match (&cfg.counts.counts_from, &split) {
        (Some(doc), _) => Some(doc.clone()),
        (None, Some(s)) => {
            let doc = build_counts_doc(
                project,
                &s.train,
                &cfg.counts.dir.clone().unwrap_or_else(out_dir),
                name,
            );
            println!("{name}: counts document built from the training part");
            Some(doc)
        }
        (None, None) => None,
    };
    if let Some(s) = &split {
        let tokens: u64 = s.train.iter().map(|(_, c)| c).sum();
        counts_info().lock().unwrap().push(format!(
            "| {name} | {} | {} / {} | {} | {} | {} / {} | {} |",
            tokens,
            s.train.len(),
            s.held_types,
            s.held_tokens,
            if cfg.counts.part == Part::Tune {
                "tune"
            } else {
                "report"
            },
            s.tune_types,
            s.report_types,
            pools
                .iter()
                .map(|(l, w)| format!("{l} {}", w.len()))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let mut arms = vec![Arm {
        baseline: false,
        table: None,
        counts: None,
        weights: None,
        use_document: false,
    }];
    if baseline_ok {
        arms.push(Arm {
            baseline: true,
            table: None,
            counts: None,
            weights: None,
            use_document: false,
        });
    }
    if cfg.table {
        match keyboard_table(cfg, lang) {
            Some(table) => arms.push(Arm {
                baseline: false,
                table: Some(table),
                counts: None,
                weights: None,
                use_document: false,
            }),
            None => println!(
                "{name}: no table arm, there is no table for this keyboard (Tamil99 has none yet)"
            ),
        }
    }
    if cfg.unit_table {
        arms.push(Arm {
            baseline: false,
            table: Some((
                json!({"schema":"pangloss.costTable","schemaVersion":1,"id":"unit","version":"1","source":"user"}),
                "user:unit".to_string(),
            )),
            counts: None,
            weights: None,
            use_document: false,
        });
    }
    let has_doc = doc_jsonl_path.is_some();
    if counts_doc.is_some() || has_doc {
        let table = if cfg.counts.counts_table {
            let t = keyboard_table(cfg, lang);
            if t.is_none() {
                println!("{name}: counts arms send no table, there is no table for this keyboard");
            }
            t
        } else {
            None
        };
        for weights in counts_weight_variants(&cfg.counts.weights) {
            arms.push(Arm {
                baseline: false,
                table: table.clone(),
                counts: counts_doc.clone(),
                weights,
                use_document: has_doc,
            });
        }
    }
    // One serve per arm, so no arm's word verdicts warm another's: a shared session lets whichever arm asks first pay for every verification and the rest read them from the verdict cache.
    let mut arm_serves: Vec<Serve> = arms.iter().map(|_| Serve::start(project)).collect();
    for (arm, arm_serve) in arms.iter().zip(&mut arm_serves) {
        if arm.use_document {
            assert!(
                arm_serve.has_document_stats,
                "{name}: serve binary does not advertise capability \"documentStats\" in ready"
            );
        }
        if let Some(doc) = &arm.counts {
            let loaded = arm_serve.ask(json!({"op":"morphemeStats","path":doc.to_string_lossy()}));
            assert_eq!(
                loaded["loaded"], true,
                "the counts document did not load: {}",
                loaded["code"]
            );
            println!(
                "{name}: counts loaded: {} morphemes, {} groups, {} parsed tokens",
                loaded["morphemes"], loaded["groups"], loaded["parsedTokens"]
            );
        }
        // Every arm's session builds its own screen before its first measured request, so no arm pays for it inside a timing.
        if let Some(first) = originals.first() {
            for _ in 0..600 {
                let warm = arm_serve
                    .ask(json!({"op":"suggest","word":first,"maxEdits":1,"timeoutMs":10000}));
                if warm["screen"] != "building" {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        }
        if arm.weights.is_some() || arm.table.is_some() {
            let label = weights_label(arm.weights.as_deref());
            probe_suggest_options(
                arm_serve,
                arm.weights.as_deref(),
                arm.table.as_ref().map(|(t, _)| t),
                &format!("{name}: arm probe failed for {label}"),
            );
        }
    }
    let accepted_corpus = accepted.iter().filter(|(_, c)| *c).count();
    let accepted_stem = accepted.iter().filter(|(_, c)| !*c).count();
    let mut rows = Vec::new();
    if has_doc {
        for (population, docs) in &doc_groups {
            let pop_accepted = docs.iter().map(|d| d.targets.len()).sum();
            for (index, &stream) in streams.iter().enumerate() {
                let stream_seed = cfg.seed ^ (index as u64 + 1).wrapping_mul(0x9E37_79B9);
                let mut rng_e1 = Rng(stream_seed);
                let mut rng_e2 = Rng(stream_seed ^ 0x517C_C1B7_2722_0A95);
                let mut rng_mixed = Rng(stream_seed ^ 0xA24B_AED4_963E_E407);
                let mut rng_real = Rng(stream_seed ^ 0x94D0_49BB_1331_11EB);
                let mut e1s: Vec<Tier> = arms.iter().map(|_| Tier::new()).collect();
                let mut e2s: Vec<Tier> = arms.iter().map(|_| Tier::new()).collect();
                let mut mixeds: Vec<Option<MixedTiers>> = arms
                    .iter()
                    .map(|_| cfg.mixed.then(|| MixedTiers::new(cfg.mixed_e1_pct)))
                    .collect();
                let (mut asked_e1, mut asked_e2, mut asked_mixed) = (0usize, 0usize, 0usize);
                let mut real_collected = Vec::new();
                for doc in docs {
                    let cases = if stream == Stream::Real {
                        let rem = cfg.accepted_words.saturating_sub(real_collected.len());
                        let c = doc_real_cases(doc, real, cfg, &mut rng_real, rem);
                        real_collected.extend(c.iter().map(|x| Case {
                            original: x.original.clone(),
                            recorded: x.recorded.clone(),
                        }));
                        c
                    } else {
                        generated_of(&doc.targets)
                    };
                    if cases.is_empty() {
                        continue;
                    }
                    for (arm, arm_serve) in arms.iter().zip(&mut arm_serves) {
                        if arm.use_document {
                            drive_document_stats(&doc.doc_id, &doc.text, |req| arm_serve.ask(req))
                                .unwrap_or_else(|e| panic!("{name}: {e}"));
                        }
                    }
                    if cfg.edit_one {
                        run_tier_into(
                            &mut serve,
                            &mut arm_serves,
                            &cases,
                            stream,
                            &typist,
                            1,
                            &arms,
                            cfg,
                            &mut rng_e1,
                            &alphabet,
                            pool,
                            Some(&doc.doc_id),
                            &mut e1s,
                            &mut asked_e1,
                        );
                    }
                    if cfg.edit_two {
                        run_tier_into(
                            &mut serve,
                            &mut arm_serves,
                            &cases,
                            stream,
                            &typist,
                            2,
                            &arms,
                            cfg,
                            &mut rng_e2,
                            &alphabet,
                            pool,
                            Some(&doc.doc_id),
                            &mut e2s,
                            &mut asked_e2,
                        );
                    }
                    if cfg.mixed {
                        let mut active_mixed: Vec<MixedTiers> = mixeds
                            .iter_mut()
                            .map(|m| m.take().expect("mixed initialized"))
                            .collect();
                        run_mixed_tier_into(
                            &mut serve,
                            &mut arm_serves,
                            &cases,
                            stream,
                            &typist,
                            &arms,
                            cfg,
                            &mut rng_mixed,
                            &alphabet,
                            pool,
                            Some(&doc.doc_id),
                            &mut active_mixed,
                            &mut asked_mixed,
                        );
                        mixeds = active_mixed.into_iter().map(Some).collect();
                    }
                    for (arm, arm_serve) in arms.iter().zip(&mut arm_serves) {
                        if arm.use_document {
                            close_document_stats(&doc.doc_id, |req| arm_serve.ask(req))
                                .unwrap_or_else(|e| panic!("{name}: {e}"));
                        }
                    }
                }
                if stream == Stream::Real {
                    let label = if population.is_empty() {
                        "all"
                    } else {
                        population.as_str()
                    };
                    record_edit_shares(label, &real_collected);
                }
                for tier in &mut e1s {
                    tier.latencies_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
                }
                for tier in &mut e2s {
                    tier.latencies_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
                }
                for m in mixeds.iter_mut().flatten() {
                    for t in [&mut m.overall, &mut m.e1_at_max2, &mut m.e2_at_max2] {
                        t.latencies_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
                    }
                    if stream == Stream::Real && m.overall.n > 0 {
                        m.e1_pct = 100.0 * m.e1_at_max2.n as f64 / m.overall.n as f64;
                    }
                }
                push_arm_rows(
                    &mut rows,
                    name,
                    stream,
                    population,
                    &arms,
                    e1s,
                    e2s,
                    mixeds,
                    pop_accepted,
                    0,
                    &load_start,
                );
            }
        }
    } else {
        for (population, generated, recorded) in &populations {
            for (index, &stream) in streams.iter().enumerate() {
                // Reseeded per stream so a stream's typos do not depend on which streams ran before it; every arm asks the same typos.
                rng = Rng(cfg.seed ^ (index as u64 + 1).wrapping_mul(0x9E37_79B9));
                let cases = if stream == Stream::Real {
                    recorded
                } else {
                    generated
                };
                let e1s = run_tier(
                    &mut serve,
                    &mut arm_serves,
                    if cfg.edit_one { cases } else { &[] },
                    stream,
                    &typist,
                    1,
                    &arms,
                    cfg,
                    &mut rng,
                    &alphabet,
                    pool,
                );
                let e2s = run_tier(
                    &mut serve,
                    &mut arm_serves,
                    if cfg.edit_two { cases } else { &[] },
                    stream,
                    &typist,
                    2,
                    &arms,
                    cfg,
                    &mut rng,
                    &alphabet,
                    pool,
                );
                let mixeds: Vec<Option<MixedTiers>> = if cfg.mixed {
                    let mut mixed_rng = Rng(cfg.seed
                        ^ (index as u64 + 1).wrapping_mul(0x9E37_79B9)
                        ^ 0xA24B_AED4_963E_E407);
                    run_mixed_tier(
                        &mut serve,
                        &mut arm_serves,
                        cases,
                        stream,
                        &typist,
                        &arms,
                        cfg,
                        &mut mixed_rng,
                        &alphabet,
                        pool,
                    )
                    .into_iter()
                    .map(Some)
                    .collect()
                } else {
                    arms.iter().map(|_| None).collect()
                };
                push_arm_rows(
                    &mut rows,
                    name,
                    stream,
                    population,
                    &arms,
                    e1s,
                    e2s,
                    mixeds,
                    accepted_corpus,
                    accepted_stem,
                    &load_start,
                );
            }
        }
    }
    rows
}

#[test]
#[ignore = "lane measurement of local grammars; counts arm (#1389): SPELLER_MEASURE_SPLIT=<types file: word<TAB>count rows or a JSON object> deals every token to training or held out (SPELLER_MEASURE_SPLIT_SEED, SPELLER_MEASURE_HELD_OUT_PCT, SPELLER_MEASURE_TUNE_PCT, SPELLER_MEASURE_SPLIT_PART=report|tune), draws targets from held-out words only and adds an arm with the counts of the training part (built by the binary under test), SPELLER_MEASURE_COUNTS_FROM=<document> uses a ready document, SPELLER_MEASURE_DOC_JSONL=<path>|<lang>=<path>,... opens per-document context via documentStats and evaluates targets from each doc (#1339), SPELLER_MEASURE_WEIGHTS=<toml>[,<toml>...] each file is its own counts arm beside the counts arm with the default weights, all on the same typos, SPELLER_MEASURE_COUNTS_TABLE=1 makes the counts arms send the keyboard cost table too (#1384); mixed-tier mode (#1384): SPELLER_MEASURE_MIXED=1 mixes 1-edit and 2-edit targets (SPELLER_MEASURE_MIXED_E1_PCT=85.2, SPELLER_MEASURE_MAX_CANDIDATES=20000 default when unset) with every request asking maxEdits=2 and reporting overall, E1-at-max2 and E2-at-max2; streams: SPELLER_MEASURE_STREAMS=uniform,own-pairs,phonetic,mixed,real,keyboard (keyboard layout: SPELLER_MEASURE_KEYBOARD=qwerty|azerty|tamil99|se, default se for an sme grammar; real fetches the typo list by rust/tools/fetch-sme-typos.ps1, or reads SPELLER_MEASURE_REAL_TYPOS; it skips with a message when neither works); SPELLER_MEASURE_BASELINE=1 also runs every stream with phonetic: false; SPELLER_MEASURE_TABLE=1 also asks every typo with the keyboard cost table of the stream's layout (not for tamil99), request by request beside the run without; SPELLER_MEASURE_NO_DEADLINE=1 sets the 10 s request timeout (the most the engine allows); real runs only on a grammar whose language tag is sme, as name or name@lang; runner: SPELLER_MEASURE=tam=<fwdata>,swh=<fwdata>,sme=<fwdata>:<words.tsv> rust/tools/pg.ps1 -Mode test -Package pg-cli -Filter speller_measure_rig --features pg-cli/foma-tools --cargo-profile release --run-ignored only"]
fn speller_measure_rig() {
    let spec = std::env::var("SPELLER_MEASURE").expect("SPELLER_MEASURE=name=path[:words.tsv],...");
    let cfg = Config::from_env();
    validate_counts_weights(&cfg.counts);
    validate_mixed_e1_pct(cfg.mixed_e1_pct);
    let streams = Stream::from_env();
    let real = streams
        .contains(&Stream::Real)
        .then(real_typos_from_env)
        .flatten();
    let mut rows = Vec::new();
    for item in spec.split(',') {
        let (label, rest) = item.split_once('=').expect("name=path");
        // `name@lang` tags the grammar's language; without a tag the name is the language.
        let (name, lang) = label.split_once('@').unwrap_or((label, label));
        let (path, words) = match rest.split_once(':') {
            Some((p, w)) => (p, Some(PathBuf::from(w))),
            None => (rest, None),
        };
        rows.extend(measure(
            name,
            Path::new(path),
            words.as_deref(),
            &cfg,
            uniform_pool,
            &streams,
            real.as_deref(),
            lang,
        ));
    }
    let table = render(&rows, &cfg);
    let dir = out_dir();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("speller-measure.md"), &table).unwrap();
    println!("{table}");
    for r in &rows {
        assert!(
            screen_works(r, cfg.edit_one, cfg.edit_two),
            "the screen does not work on {}",
            r.name
        );
    }
}
