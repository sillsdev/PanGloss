//! Speller 1.0 measurement (#1059): typo recall, latency, incomplete and screen rejection rate per grammar, counts and timings only.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Instant;

use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");
/// The #919 budgets in milliseconds: edit 1 p50 and edit 2 p50.
const BUDGET_E1_MS: f64 = 300.0;
const BUDGET_E2_MS: f64 = 1000.0;
/// Suggestions asked for; top-5 recall needs at least 5.
const MAX_SUGGESTIONS: u64 = 10;

struct Config {
    accepted_words: usize,
    min_len: usize,
    max_len: usize,
    timeout_ms: u64,
    seed: u64,
}

impl Config {
    fn from_env() -> Config {
        let num = |k: &str, d: u64| {
            std::env::var(k)
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(d)
        };
        Config {
            accepted_words: num("SPELLER_MEASURE_WORDS", 500) as usize,
            min_len: num("SPELLER_MEASURE_MIN_LEN", 4) as usize,
            max_len: num("SPELLER_MEASURE_MAX_LEN", 14) as usize,
            timeout_ms: num("SPELLER_MEASURE_TIMEOUT_MS", 10_000),
            seed: num("SPELLER_MEASURE_SEED", 1059),
        }
    }
}

/// Seeded splitmix64, so a run repeats.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Hook for keyboard-weighted typos (#1058): the letters a substitution or insertion may use for `from`, with weights. The default is uniform over the grammar's own alphabet.
type SubstitutionPool = fn(from: Option<char>, alphabet: &[char]) -> Vec<(char, u32)>;

fn uniform_pool(_from: Option<char>, alphabet: &[char]) -> Vec<(char, u32)> {
    alphabet.iter().map(|c| (*c, 1)).collect()
}

fn pick(rng: &mut Rng, pool: Vec<(char, u32)>, not: Option<char>) -> char {
    let pool: Vec<_> = pool.into_iter().filter(|(c, _)| Some(*c) != not).collect();
    let total: u64 = pool.iter().map(|(_, w)| u64::from(*w)).sum();
    let mut at = rng.next() % total.max(1);
    for (c, w) in &pool {
        if at < u64::from(*w) {
            return *c;
        }
        at -= u64::from(*w);
    }
    pool[0].0
}

/// One edit: substitution, deletion, insertion or adjacent transposition.
fn one_edit(rng: &mut Rng, word: &[char], alphabet: &[char], pool: SubstitutionPool) -> Vec<char> {
    let mut w = word.to_vec();
    match rng.below(4) {
        0 => {
            let i = rng.below(w.len());
            w[i] = pick(rng, pool(Some(w[i]), alphabet), Some(w[i]));
        }
        1 => {
            w.remove(rng.below(w.len()));
        }
        2 => {
            let i = rng.below(w.len() + 1);
            w.insert(i, pick(rng, pool(None, alphabet), None));
        }
        _ => {
            let i = rng.below(w.len() - 1);
            w.swap(i, i + 1);
        }
    }
    w
}

/// Optimal-string-alignment distance: Damerau-Levenshtein with adjacent transposition.
fn osa(a: &[char], b: &[char]) -> usize {
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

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
        Serve {
            child,
            stdin,
            stdout,
            next_id: 0,
        }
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

#[derive(Default)]
struct Tier {
    n: usize,
    top1: usize,
    top5: usize,
    latencies_ms: Vec<f64>,
    deadline: usize,
    more_behind: usize,
    skipped: usize,
    tried: u64,
    screened_out: u64,
    screen_used: usize,
    screen_refused: usize,
    unavailable_at: Vec<usize>,
    edits_applied_min: u64,
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    sorted[(((sorted.len() - 1) as f64) * p).round() as usize]
}

struct GrammarRow {
    name: String,
    accepted_corpus: usize,
    accepted_stem: usize,
    e1: Tier,
    e2: Tier,
    load_start: String,
    load_end: String,
}

fn run_tier(
    serve: &mut Serve,
    originals: &[String],
    edits: u64,
    cfg: &Config,
    rng: &mut Rng,
    alphabet: &[char],
    pool: SubstitutionPool,
) -> Tier {
    let mut tier = Tier {
        edits_applied_min: u64::MAX,
        ..Default::default()
    };
    for original in originals {
        let chars: Vec<char> = original.chars().collect();
        let mut typo = None;
        for _ in 0..20 {
            let mut t = one_edit(rng, &chars, alphabet, pool);
            if edits == 2 {
                t = one_edit(rng, &t, alphabet, pool);
            }
            if !t.is_empty()
                && osa(&chars, &t) as u64 == edits
                && !serve.accepted(&[t.iter().collect()])[0]
            {
                typo = Some(t.iter().collect::<String>());
                break;
            }
        }
        let Some(typo) = typo else { continue };
        let started = Instant::now();
        let a = serve
            .ask(json!({"op":"suggest","word":typo,"maxEdits":edits,"timeoutMs":cfg.timeout_ms,"maxSuggestions":MAX_SUGGESTIONS}));
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        let Some(group) = a["results"].get(0) else {
            tier.skipped += 1;
            continue;
        };
        tier.n += 1;
        tier.latencies_ms.push(ms);
        tier.screen_used += usize::from(a["screen"] == "used");
        tier.screen_refused += usize::from(a["screen"] == "refused");
        if a["screen"] == "unavailable" {
            tier.unavailable_at.push(tier.n - 1);
        }
        tier.edits_applied_min = tier
            .edits_applied_min
            .min(a["maxEditsApplied"].as_u64().unwrap_or(0));
        let stopped_on_deadline = group["stopReason"] == "deadline";
        tier.deadline += usize::from(stopped_on_deadline);
        tier.more_behind += usize::from(group["complete"] != true && !stopped_on_deadline);
        tier.tried += group["candidatesTried"].as_u64().unwrap_or(0);
        tier.screened_out += group["screenedOut"].as_u64().unwrap_or(0);
        let ranked: Vec<String> = group["suggestions"]
            .as_array()
            .map(|s| {
                s.iter()
                    .filter_map(|x| x["word"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let at = ranked.iter().position(|w| w.nfc().eq(original.nfc()));
        tier.top1 += usize::from(at == Some(0));
        tier.top5 += usize::from(at.is_some_and(|i| i < 5));
    }
    tier.latencies_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    tier
}

fn measure(
    name: &str,
    project: &Path,
    words_path: Option<&Path>,
    cfg: &Config,
    pool: SubstitutionPool,
) -> GrammarRow {
    let (mut corpus, mut stems) = match words_path {
        Some(p) => (words_file(p), Vec::new()),
        None => project_words(project),
    };
    let load_start = load_one_minute();
    let mut rng = Rng(cfg.seed);
    let mut serve = Serve::start(project);
    let mut accepted: Vec<(String, bool)> = Vec::new();
    let mut seen = HashSet::new();
    for (list, is_corpus) in [(&mut corpus, true), (&mut stems, false)] {
        let mut cands: Vec<String> = list
            .drain(..)
            .map(|w| w.nfc().collect::<String>())
            .filter(|w| {
                (cfg.min_len..=cfg.max_len).contains(&w.chars().count())
                    && w.chars().all(char::is_alphabetic)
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
    let mut alphabet: Vec<char> = accepted
        .iter()
        .flat_map(|(w, _)| w.chars())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    alphabet.sort();
    let originals: Vec<String> = accepted.iter().map(|(w, _)| w.clone()).collect();
    if std::env::var("SPELLER_MEASURE_WARMUP").map_or(true, |v| v != "0") {
        let warm =
            serve.ask(json!({"op":"suggest","word":originals[0],"maxEdits":1,"timeoutMs":10000}));
        println!("{name}: warm-up screen state {}", warm["screen"]);
    }
    let e1 = run_tier(&mut serve, &originals, 1, cfg, &mut rng, &alphabet, pool);
    let e2 = run_tier(&mut serve, &originals, 2, cfg, &mut rng, &alphabet, pool);
    for (label, t) in [("E1", &e1), ("E2", &e2)] {
        println!(
            "{name} {label}: screen unavailable {} of {} at request positions {:?}",
            t.unavailable_at.len(),
            t.n,
            t.unavailable_at
                .iter()
                .take(5)
                .chain(t.unavailable_at.iter().rev().take(2))
                .collect::<Vec<_>>()
        );
    }
    GrammarRow {
        name: name.to_string(),
        accepted_corpus: accepted.iter().filter(|(_, c)| *c).count(),
        accepted_stem: accepted.iter().filter(|(_, c)| !*c).count(),
        e1,
        e2,
        load_start,
        load_end: load_one_minute(),
    }
}

fn load_one_minute() -> String {
    std::fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|l| l.split_whitespace().next().map(str::to_string))
        .unwrap_or_else(|| "n/a".to_string())
}

fn pct(a: usize, b: usize) -> String {
    format!(
        "{:.1}%",
        if b == 0 {
            0.0
        } else {
            100.0 * a as f64 / b as f64
        }
    )
}

fn main_commit() -> String {
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    git(&["merge-base", "HEAD", "origin/main"])
        .and_then(|base| git(&["rev-parse", "--short=9", &base]))
        .unwrap_or_else(|| "unknown".to_string())
}

fn render(rows: &[GrammarRow], cfg: &Config) -> String {
    let cores = std::thread::available_parallelism().map_or(0, |n| n.get());
    let mut out = format!(
        "# Speller measurement (#1059)\n\nCounts and timings only; no word forms. Measured on the PanGloss main commit `{}` (this branch's merge base). Grammars are measured one at a time against `pangloss serve` defaults, on a {cores}-core host that was not idle: the `load` column is the 1-minute load average when that grammar started and finished, and absolute ms are inflated by it. Seed {}, request timeout {} ms, at most {MAX_SUGGESTIONS} suggestions, one warm-up request per grammar so the screen is built, uniform typo weights (keyboard weighting is the `SubstitutionPool` hook, #1058).\n\n- `deadline`: the search stopped on the request timeout. `more behind`: it stopped incomplete for another reason, in practice a full suggestion list with more candidates behind it. A search that neither stopped is complete.\n- `screen rejection` is screened-out over candidates reached before the search stopped, including case and diacritic candidates; on a search the deadline cut short it describes the cheap prefix of the candidate order.\n- `budget p50` compares the p50 with the #919 budget (E1 0.3 s, E2 1 s); with the timeout above the budget, a deadline-bound search is distinguishable from a slow one.\n\n",
        main_commit(), cfg.seed, cfg.timeout_ms
    );
    out += "| grammar | edits | accepted words (corpus/stem) | typos | top-1 | top-5 | p50 ms | p99 ms | deadline | more behind | skipped | screen used | screen unavailable | screen refused | screen rejection | budget p50 | load |\n|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|\n";
    for r in rows {
        for (label, t, budget) in [("1", &r.e1, BUDGET_E1_MS), ("2", &r.e2, BUDGET_E2_MS)] {
            let p50 = percentile(&t.latencies_ms, 0.5);
            out += &format!(
                "| {} | {} | {} ({}/{}) | {} | {} | {} | {:.0} | {:.0} | {} | {} | {} | {}/{} | {} | {} | {} | {} (<= {:.0}) | {} to {} |\n",
                r.name, label, r.accepted_corpus + r.accepted_stem, r.accepted_corpus, r.accepted_stem, t.n,
                pct(t.top1, t.n), pct(t.top5, t.n), p50, percentile(&t.latencies_ms, 0.99),
                pct(t.deadline, t.n), pct(t.more_behind, t.n), t.skipped, t.screen_used, t.n, t.unavailable_at.len(), t.screen_refused,
                pct(t.screened_out as usize, t.tried as usize),
                if p50 <= budget { "pass" } else { "miss" }, budget, r.load_start, r.load_end
            );
        }
    }
    out
}

fn out_dir() -> PathBuf {
    std::env::var("SPELLER_MEASURE_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../receipts/speller-measure")
        })
}

/// The gate: after the warm-up request the screen backed every request of the grammar, no request went unanswered, and the screen rejected candidates at both edit distances.
fn screen_works(r: &GrammarRow) -> bool {
    [&r.e1, &r.e2].iter().all(|t| {
        t.n > 0
            && t.skipped == 0
            && t.screen_used == t.n
            && t.screen_refused == 0
            && t.unavailable_at.is_empty()
            && t.screened_out > 0
    })
}

#[test]
fn speller_measure_harness_runs_on_the_fixture_grammar() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR"));
    let grammar = data.join("tests/data/speller_measure_fixture.xml");
    let words = data.join("tests/data/speller_measure_fixture_words.txt");
    let cfg = Config {
        accepted_words: 6,
        min_len: 3,
        max_len: 14,
        timeout_ms: 5000,
        seed: 7,
    };
    let row = measure("fixture", &grammar, Some(&words), &cfg, uniform_pool);
    assert_eq!(row.accepted_corpus, 6, "every fixture word is accepted");
    assert!(row.e1.n > 0 && row.e2.n > 0);
    assert!(screen_works(&row), "the screen backs every E1 answer");
    assert!(render(&[row], &cfg).contains("| fixture | 1 |"));
}

#[test]
#[ignore = "lane measurement of local grammars; runner: SPELLER_MEASURE=tam=<fwdata>,swh=<fwdata>,sme=<fwdata>:<words.tsv> rust/tools/pg.ps1 -Mode test -Package pg-cli -Filter speller_measure_rig --features pg-cli/foma-tools -- --ignored"]
fn speller_measure_rig() {
    let spec = std::env::var("SPELLER_MEASURE").expect("SPELLER_MEASURE=name=path[:words.tsv],...");
    let cfg = Config::from_env();
    let mut rows = Vec::new();
    for item in spec.split(',') {
        let (name, rest) = item.split_once('=').expect("name=path");
        let (path, words) = match rest.split_once(':') {
            Some((p, w)) => (p, Some(PathBuf::from(w))),
            None => (rest, None),
        };
        rows.push(measure(
            name,
            Path::new(path),
            words.as_deref(),
            &cfg,
            uniform_pool,
        ));
    }
    let table = render(&rows, &cfg);
    let dir = out_dir();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("speller-measure.md"), &table).unwrap();
    println!("{table}");
    for r in &rows {
        assert!(screen_works(r), "the screen does not work on {}", r.name);
    }
}
