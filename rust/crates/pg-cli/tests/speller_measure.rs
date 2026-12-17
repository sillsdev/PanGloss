//! Speller 1.0 measurement (#1059): typo recall, latency, incomplete and screen rejection rate per grammar, counts and timings only.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::OnceLock;
use std::time::Instant;

use serde_json::{json, Value};
use unicode_normalization::char::canonical_combining_class;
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
    /// Also run every stream with `phonetic: false` (the baseline without the phonetic tiers).
    baseline: bool,
    /// The layout the `keyboard` stream types on: `qwerty`, `azerty` or `tamil99`; by default `tamil99` for a `tam` grammar and `qwerty` for any other.
    keyboard: Option<String>,
    /// Also run every stream with the keyboard `costTable` of the layout the `keyboard` stream types on, interleaved request by request with the arm without it (#1052 slice 1).
    table: bool,
    /// Also run a table that costs every edit 1.0 (`SPELLER_MEASURE_UNIT_TABLE`): the costed search with nothing cheaper than the default, which separates the costed path's own price from the price of 0.5-cost neighbours.
    unit_table: bool,
    /// Whether to measure one-edit typos (`SPELLER_MEASURE_E1`, default on); off, the E1 rows are empty.
    edit_one: bool,
    /// Whether to measure two-edit typos (`SPELLER_MEASURE_E2`, default on); off, the E2 rows are empty.
    edit_two: bool,
    /// `maxCandidates` on every request (`SPELLER_MEASURE_MAX_CANDIDATES`, 0 = none): a work bound that does not depend on the clock.
    max_candidates: u64,
    /// The counts arm and the split its words come from (#1389).
    counts: CountsCfg,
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
            // No-deadline mode asks for the longest timeout the engine allows (10 s) and, unless `SPELLER_MEASURE_MAX_CANDIDATES` is set, nothing else; set it for a run that does not depend on the clock.
            timeout_ms: if num("SPELLER_MEASURE_NO_DEADLINE", 0) != 0 {
                10_000
            } else {
                num("SPELLER_MEASURE_TIMEOUT_MS", 10_000)
            },
            seed: num("SPELLER_MEASURE_SEED", 1059),
            baseline: num("SPELLER_MEASURE_BASELINE", 0) != 0,
            keyboard: std::env::var("SPELLER_MEASURE_KEYBOARD").ok(),
            table: num("SPELLER_MEASURE_TABLE", 0) != 0,
            unit_table: num("SPELLER_MEASURE_UNIT_TABLE", 0) != 0,
            edit_one: num("SPELLER_MEASURE_E1", 1) != 0,
            edit_two: num("SPELLER_MEASURE_E2", 1) != 0,
            max_candidates: num("SPELLER_MEASURE_MAX_CANDIDATES", 0),
            counts: CountsCfg::from_env(),
        }
    }
}

/// Which part of the held-out words the typo targets are drawn from. The two parts never share a word, so a weight sweep tunes on `Tune` and the final report is read on `Report`.
#[derive(Copy, Clone, PartialEq, Eq, Debug, Default)]
enum Part {
    Tune,
    #[default]
    Report,
}

/// The label of the counts arm that keeps the default weights.
const DEFAULT_WEIGHTS: &str = "default weights";

/// The weights each counts arm sends: the default (no file), then every named file in order. Several files in one run are scored on the same typos (#1384).
fn counts_weight_variants(files: &[PathBuf]) -> Vec<Option<PathBuf>> {
    std::iter::once(None)
        .chain(files.iter().cloned().map(Some))
        .collect()
}

/// Checks `SPELLER_MEASURE_WEIGHTS` before any split, sampling, or counts build: requires counts, existing files, and unique basenames (#1384).
fn validate_counts_weights(cfg: &CountsCfg) {
    if cfg.weights.is_empty() {
        return;
    }
    assert!(
        cfg.split.is_some() || cfg.counts_from.is_some(),
        "SPELLER_MEASURE_WEIGHTS requires SPELLER_MEASURE_SPLIT or SPELLER_MEASURE_COUNTS_FROM"
    );
    let mut seen = HashSet::new();
    for w in &cfg.weights {
        assert!(w.is_file(), "weights file does not exist: {}", w.display());
        let base = w
            .file_name()
            .unwrap_or_else(|| panic!("weights path has no file name: {}", w.display()))
            .to_os_string();
        assert!(
            seen.insert(base.clone()),
            "duplicate weights file basename: {}",
            base.to_string_lossy()
        );
    }
}

/// The counts arm (#1389): the same requests with and without a morpheme-stats document, and with a given weights file. The document is whatever the binary under test writes and reads, so the harness does not depend on its version.
#[derive(Clone, Debug)]
struct CountsCfg {
    /// Word types with token counts (`word<TAB>count` rows, or a JSON object of word to count) that are split into a training part and held-out words.
    split: Option<PathBuf>,
    /// Seed of the split; recorded in the report.
    split_seed: u64,
    /// Percent of every word's tokens held out of training.
    held_out_pct: u64,
    /// Percent of the held-out word types that belong to the tuning part.
    tune_pct: u64,
    /// The part the targets are drawn from.
    part: Part,
    /// A ready counts document, used instead of building one from the training part.
    counts_from: Option<PathBuf>,
    /// `pangloss-suggest-weights/v1` files (`SPELLER_MEASURE_WEIGHTS`, comma separated). Each one is its own counts arm, all scored on the same typos, next to the counts arm that keeps the default weights, so a grid of weights costs one typo generation (#1384).
    weights: Vec<PathBuf>,
    /// The counts arms also send the keyboard `costTable` (`SPELLER_MEASURE_COUNTS_TABLE`, #1384): the weight `units_per_nat` is invisible without a table, which gives edits different prices.
    counts_table: bool,
    /// Where the training text and counts document are written; the run's output directory when absent.
    dir: Option<PathBuf>,
}

impl Default for CountsCfg {
    fn default() -> Self {
        CountsCfg {
            split: None,
            split_seed: 1389,
            held_out_pct: 20,
            tune_pct: 25,
            part: Part::Report,
            counts_from: None,
            weights: Vec::new(),
            counts_table: false,
            dir: None,
        }
    }
}

impl CountsCfg {
    fn from_env() -> CountsCfg {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let num = |k: &str, d: u64| var(k).and_then(|v| v.parse().ok()).unwrap_or(d);
        let d = CountsCfg::default();
        CountsCfg {
            split: var("SPELLER_MEASURE_SPLIT").map(PathBuf::from),
            split_seed: num("SPELLER_MEASURE_SPLIT_SEED", d.split_seed),
            held_out_pct: num("SPELLER_MEASURE_HELD_OUT_PCT", d.held_out_pct),
            tune_pct: num("SPELLER_MEASURE_TUNE_PCT", d.tune_pct),
            part: match var("SPELLER_MEASURE_SPLIT_PART").as_deref() {
                None | Some("report") => Part::Report,
                Some("tune") => Part::Tune,
                Some(other) => {
                    panic!("SPELLER_MEASURE_SPLIT_PART is report or tune, not {other:?}")
                }
            },
            counts_from: var("SPELLER_MEASURE_COUNTS_FROM").map(PathBuf::from),
            weights: var("SPELLER_MEASURE_WEIGHTS")
                .map(|v| {
                    v.split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(PathBuf::from)
                        .collect()
                })
                .unwrap_or_default(),
            counts_table: num("SPELLER_MEASURE_COUNTS_TABLE", 0) != 0,
            dir: None,
        }
    }
}

/// Word types and token counts from `word<TAB>count` rows (a header or a row without a count is skipped) or a JSON object of word to count, in NFC, counts of equal words added, sorted by word.
fn read_types(path: &Path) -> Vec<(String, u64)> {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read types file: {e}"));
    let mut merged: std::collections::BTreeMap<String, u64> = Default::default();
    if path.extension().is_some_and(|e| e == "json") {
        let v: Value = serde_json::from_str(&text).expect("types JSON");
        for (w, c) in v.as_object().expect("types JSON is an object") {
            // A weight may be fractional; a token count is its rounded value, at least 1.
            let c = c.as_f64().unwrap_or(0.0).round().max(1.0) as u64;
            *merged.entry(w.nfc().collect()).or_default() += c;
        }
    } else {
        for line in text.lines() {
            let mut f = line.split('\t');
            if let (Some(w), Some(c)) = (f.next(), f.next()) {
                if let (false, Ok(c)) = (w.is_empty(), c.trim().parse::<u64>()) {
                    *merged.entry(w.nfc().collect()).or_default() += c;
                }
            }
        }
    }
    merged.into_iter().collect()
}

/// FNV-1a of a word, the per-word half of a split seed.
fn fnv(word: &str) -> u64 {
    word.bytes().fold(0xCBF2_9CE4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3)
    })
}

/// The words of one split: the training tokens, and the held-out words of the chosen part, those with no training token (`unseen`) and those with some (`seen`).
#[derive(Debug, Default)]
struct Split {
    /// Training tokens per word type, for the counts document.
    train: Vec<(String, u64)>,
    unseen: Vec<String>,
    seen: Vec<String>,
    /// Held-out word types over both parts, and tokens held out.
    held_types: usize,
    held_tokens: u64,
    /// Word types of the tuning part and of the report part.
    tune_types: usize,
    report_types: usize,
}

/// Each token of a type goes to the held-out side with probability `held_out_pct`, drawn from the word and the seed alone, so the split repeats and does not depend on file order. A type with a held-out token is a held-out word; it is `seen` when it also has a training token. Held-out types are then dealt to the tuning part (`tune_pct` percent, by a second hash) or the report part, and only `part`'s words become targets.
fn split_types(types: &[(String, u64)], cfg: &CountsCfg) -> Split {
    let mut s = Split::default();
    for (word, count) in types {
        let mut rng = Rng(fnv(word) ^ cfg.split_seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let held = (0..*count)
            .filter(|_| rng.next() % 100 < cfg.held_out_pct)
            .count() as u64;
        if count - held > 0 {
            s.train.push((word.clone(), count - held));
        }
        if held == 0 {
            continue;
        }
        s.held_types += 1;
        s.held_tokens += held;
        let mut deal = Rng(fnv(word) ^ !cfg.split_seed);
        let tune = deal.next() % 100 < cfg.tune_pct;
        if tune {
            s.tune_types += 1;
        } else {
            s.report_types += 1;
        }
        if tune == (cfg.part == Part::Tune) {
            if count - held > 0 {
                s.seen.push(word.clone());
            } else {
                s.unseen.push(word.clone());
            }
        }
    }
    s
}

/// Writes the training tokens as text (a word repeated by its count, 64 words to a line) and has the binary under test count them into a document. Returns the document's path.
fn build_counts_doc(project: &Path, train: &[(String, u64)], dir: &Path, name: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let text = dir.join(format!("train-{name}.txt"));
    let doc = dir.join(format!("counts-{name}.json"));
    let mut out = std::io::BufWriter::new(std::fs::File::create(&text).unwrap());
    let mut on_line = 0;
    for (w, c) in train {
        for _ in 0..*c {
            write!(out, "{}{w}", if on_line == 0 { "" } else { " " }).unwrap();
            on_line += 1;
            if on_line == 64 {
                writeln!(out).unwrap();
                on_line = 0;
            }
        }
    }
    writeln!(out).unwrap();
    drop(out);
    let bin = std::env::var("SPELLER_MEASURE_BIN").unwrap_or_else(|_| BIN.to_string());
    let status = Command::new(bin)
        .arg("morpheme-stats")
        .arg(project)
        .arg(&text)
        .arg("--out")
        .arg(&doc)
        .stdout(Stdio::null())
        .status()
        .expect("run pangloss morpheme-stats");
    assert!(status.success(), "pangloss morpheme-stats failed");
    doc
}

/// One line per population of recorded misspellings: how many are one, two and three or more edits from the correct word (#1384).
fn edit_shares_info() -> &'static std::sync::Mutex<Vec<String>> {
    static INFO: OnceLock<std::sync::Mutex<Vec<String>>> = OnceLock::new();
    INFO.get_or_init(Default::default)
}

/// The counts of one, two and three-or-more-edit recorded misspellings.
fn edit_tiers(cases: &[Case]) -> [usize; 3] {
    let mut c = [0usize; 3];
    for case in cases {
        if let Some((typo, _)) = &case.recorded {
            let d = osa(&units(&case.original), &units(typo));
            if d > 0 {
                c[d.clamp(1, 3) - 1] += 1;
            }
        }
    }
    c
}

/// Facts about the counts runs, printed in the report header: figures only.
fn counts_info() -> &'static std::sync::Mutex<Vec<String>> {
    static INFO: OnceLock<std::sync::Mutex<Vec<String>>> = OnceLock::new();
    INFO.get_or_init(Default::default)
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

/// A letter as the typist sees it: a base character with its combining marks, in NFD (the same unit definition as `candidates::units` in pg-service, kept here so the measurement does not depend on the code under test). A Tamil consonant with its pulli is one unit.
fn is_mark(c: char) -> bool {
    canonical_combining_class(c) != 0
        || matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/// The units of a word, which is turned to NFD first.
fn units(word: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in word.nfd() {
        match out.last_mut() {
            Some(last) if is_mark(c) => last.push(c),
            _ => out.push(c.to_string()),
        }
    }
    out
}

/// A word the harness may start from: letters and the marks that go with them.
fn is_word_text(w: &str) -> bool {
    w.chars().all(|c| c.is_alphabetic() || is_mark(c))
}

/// Hook for keyboard-weighted typos (#1058): the units a substitution may use for `from`, with weights. For an insertion `from` is the unit next to the place, so a keyboard pool can slip from a neighbouring key. An empty answer means the pool knows no neighbour, and the typo falls back to uniform. The default is uniform over the grammar's own alphabet.
type SubstitutionPool = fn(from: Option<&str>, alphabet: &[String]) -> Vec<(String, u32)>;

fn uniform_pool(_from: Option<&str>, alphabet: &[String]) -> Vec<(String, u32)> {
    alphabet.iter().map(|c| (c.clone(), 1)).collect()
}

/// Key adjacency written by hand in `tests/data/keyboard_adjacency.tsv`: layout, key, neighbours. Nothing in it comes from a cost-table builder.
fn adjacency() -> &'static HashMap<String, HashMap<char, Vec<char>>> {
    static TABLE: OnceLock<HashMap<String, HashMap<char, Vec<char>>>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut out: HashMap<String, HashMap<char, Vec<char>>> = HashMap::new();
        for line in include_str!("data/keyboard_adjacency.tsv").lines() {
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            let mut f = line.split('\t');
            let (layout, key, near) = (f.next().unwrap(), f.next().unwrap(), f.next().unwrap());
            out.entry(layout.to_string())
                .or_default()
                .insert(key.chars().next().unwrap(), near.chars().collect());
        }
        out
    })
}

/// One key from the adjacency fixture as a unit in NFD when it is a single unit (such as `á` or `š` on `se`), else verbatim (such as Tamil `ஔ`, whose NFD is two units).
fn key_unit(c: char) -> String {
    let s = c.to_string();
    let u = units(&s);
    if u.len() == 1 {
        u.into_iter().next().unwrap()
    } else {
        s
    }
}

/// The units a slip from `from` reaches on `layout`: if the unit itself is a key on `layout` (in NFC, since `units` stores NFD), each neighbour of that key; else each neighbour of its base key carrying the marks of `from`.
fn adjacent_pool(layout: &str, from: Option<&str>) -> Vec<(String, u32)> {
    let Some(from) = from else { return Vec::new() };
    let table = &adjacency()[layout];
    let nfc_lower: String = from.nfc().flat_map(char::to_lowercase).collect();
    let mut nfc_chars = nfc_lower.chars();
    if let (Some(key), None) = (nfc_chars.next(), nfc_chars.next()) {
        if let Some(near) = table.get(&key) {
            return near.iter().map(|&n| (key_unit(n), 1)).collect();
        }
    }
    let mut chars = from.chars();
    let Some(base) = chars.next() else {
        return Vec::new();
    };
    let marks: String = chars.collect();
    let base = base.to_lowercase().next().unwrap_or(base);
    table
        .get(&base)
        .map(|near| {
            near.iter()
                .map(|&n| (format!("{}{marks}", key_unit(n)), 1))
                .collect()
        })
        .unwrap_or_default()
}

fn qwerty_pool(from: Option<&str>, _alphabet: &[String]) -> Vec<(String, u32)> {
    adjacent_pool("qwerty", from)
}

fn azerty_pool(from: Option<&str>, _alphabet: &[String]) -> Vec<(String, u32)> {
    adjacent_pool("azerty", from)
}

fn tamil99_pool(from: Option<&str>, _alphabet: &[String]) -> Vec<(String, u32)> {
    adjacent_pool("tamil99", from)
}

fn se_pool(from: Option<&str>, _alphabet: &[String]) -> Vec<(String, u32)> {
    adjacent_pool("se", from)
}

/// The layout a language types on when `SPELLER_MEASURE_KEYBOARD` names none: Tamil99 for `tam`, Northern Sami (`se`, #1384) for `sme`, QWERTY otherwise.
fn default_layout(lang: &str) -> &'static str {
    match lang {
        "tam" => "tamil99",
        "sme" => "se",
        _ => "qwerty",
    }
}

/// The pool the `keyboard` stream uses: the named layout, else the language's default layout (`default_layout`).
fn keyboard_pool(cfg: &Config, lang: &str) -> SubstitutionPool {
    match cfg
        .keyboard
        .as_deref()
        .unwrap_or_else(|| default_layout(lang))
    {
        "qwerty" => qwerty_pool,
        "azerty" => azerty_pool,
        "tamil99" => tamil99_pool,
        "se" => se_pool,
        other => panic!("unknown keyboard layout {other:?}"),
    }
}

/// A pick from the pool without `not`; uniform over the alphabet when the pool has nothing.
fn pick(
    rng: &mut Rng,
    pool: Vec<(String, u32)>,
    alphabet: &[String],
    not: Option<&str>,
) -> Option<String> {
    let live = |p: Vec<(String, u32)>| -> Vec<(String, u32)> {
        p.into_iter()
            .filter(|(c, _)| Some(c.as_str()) != not)
            .collect()
    };
    let mut pool = live(pool);
    if pool.is_empty() {
        pool = live(uniform_pool(None, alphabet));
    }
    let total: u64 = pool.iter().map(|(_, w)| u64::from(*w)).sum();
    if total == 0 {
        return None;
    }
    let mut at = rng.next() % total;
    for (c, w) in &pool {
        if at < u64::from(*w) {
            return Some(c.clone());
        }
        at -= u64::from(*w);
    }
    None
}

/// One edit over units: substitution, deletion, insertion or adjacent transposition. When no letter can be chosen the word is returned unchanged, and the caller rejects it as no typo.
fn one_edit(
    rng: &mut Rng,
    word: &[String],
    alphabet: &[String],
    pool: SubstitutionPool,
) -> Vec<String> {
    let mut w = word.to_vec();
    match rng.below(4) {
        0 => {
            let i = rng.below(w.len());
            if let Some(u) = pick(rng, pool(Some(&w[i]), alphabet), alphabet, Some(&w[i])) {
                w[i] = u;
            }
        }
        1 => {
            w.remove(rng.below(w.len()));
        }
        2 => {
            let i = rng.below(w.len() + 1);
            let beside = if i > 0 { w.get(i - 1) } else { w.get(i) };
            if let Some(u) = pick(
                rng,
                pool(beside.map(String::as_str), alphabet),
                alphabet,
                None,
            ) {
                w.insert(i, u);
            }
        }
        _ => {
            let i = rng.below(w.len() - 1);
            w.swap(i, i + 1);
        }
    }
    w
}

/// Optimal-string-alignment distance: Damerau-Levenshtein with adjacent transposition, over units.
fn osa<T: PartialEq>(a: &[T], b: &[T]) -> usize {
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

/// How typos are made. `Uniform` is the control; `Keyboard` makes one-edit slips between keys that touch on a hand-written layout (substitution and insertion by a neighbour of the key meant); `OwnPairs` swaps by the grammar's own phonetic pairs, so it is a coverage ceiling, not an independent test; `Phonetic` swaps by a test-only table of sound neighbours; `Mixed` is a phonetic swap, half of the time followed by a uniform edit; `Real` replays GiellaLT's recorded misspellings.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
enum Stream {
    Uniform,
    OwnPairs,
    Phonetic,
    Mixed,
    Real,
    Keyboard,
}

impl Stream {
    const ALL: [Stream; 6] = [
        Stream::Uniform,
        Stream::OwnPairs,
        Stream::Phonetic,
        Stream::Mixed,
        Stream::Real,
        Stream::Keyboard,
    ];

    fn name(self) -> &'static str {
        match self {
            Stream::Uniform => "uniform",
            Stream::OwnPairs => "own-pairs",
            Stream::Phonetic => "phonetic",
            Stream::Mixed => "mixed",
            Stream::Real => "real",
            Stream::Keyboard => "keyboard",
        }
    }

    /// The name the report prints; `own-pairs` says what it is.
    fn label(self) -> String {
        match self {
            Stream::OwnPairs => "own-pairs (coverage ceiling)".to_string(),
            s => s.name().to_string(),
        }
    }

    /// Streams from a comma list such as `uniform,phonetic`; `all` is every stream.
    fn parse_list(list: &str) -> Vec<Stream> {
        if list.trim() == "all" {
            return Stream::ALL.to_vec();
        }
        list.split(',')
            .map(|n| {
                Stream::ALL
                    .into_iter()
                    .find(|s| s.name() == n.trim())
                    .unwrap_or_else(|| panic!("unknown typo stream {n:?}"))
            })
            .collect()
    }

    fn from_env() -> Vec<Stream> {
        Stream::parse_list(
            &std::env::var("SPELLER_MEASURE_STREAMS").unwrap_or_else(|_| "uniform".into()),
        )
    }
}

/// Test-only sound neighbours for the `phonetic` stream, each pair both ways; sources in `SOUND_NEIGHBOUR_SOURCES`.
const SOUND_NEIGHBOURS: &[(&str, &str)] = &[
    ("p", "b"),
    ("t", "d"),
    ("k", "g"),
    ("f", "v"),
    ("s", "z"),
    ("c", "k"),
    ("c", "s"),
    ("i", "y"),
    ("e", "i"),
    ("o", "u"),
    ("a", "e"),
    ("sh", "s"),
    ("ch", "c"),
    ("ph", "f"),
    ("th", "t"),
    ("kh", "k"),
    ("ng", "n"),
    ("aa", "a"),
    ("ee", "e"),
    ("oo", "o"),
];

/// Published descriptions each row group was written from, printed in the report header.
const SOUND_NEIGHBOUR_SOURCES: &str = "voicing, place and affricate rows (p/b to c/s) and vowel height and rounding rows (i/y to a/e): the IPA chart (Handbook of the International Phonetic Association, 1999); digraph rows (sh/s to ng/n): Wikipedia, Digraph (orthography); doubled-vowel rows (aa/a to oo/o): Wikipedia, Vowel length";

/// Rows of `SOUND_NEIGHBOURS` that overlap the corrector's multigraph and geminate pair sources.
const OVERLAPS_OWN_SOURCES: &[&str] = &["sh", "ch", "ph", "th", "kh", "ng", "aa", "ee", "oo"];

/// Every `(from, to)` swap the grammar's phonetic pairs state, both ways for a bidirectional pair.
fn own_swaps(project: &Path) -> Vec<(String, String)> {
    let ext = project.extension().and_then(|e| e.to_str()).unwrap_or("");
    let grammar = match ext {
        "json" | "fwdata" => {
            let snapshot = if ext == "json" {
                let json = std::fs::read_to_string(project).expect("read snapshot");
                pg_snapshot::Snapshot::from_json(&json).expect("parse snapshot")
            } else {
                pg_fwdata::import_file(project).expect("import fwdata").0
            };
            pg_grammar::compile::test_support::compile_grammar(&snapshot)
                .expect("compile grammar")
                .0
        }
        _ => pg_grammar::load(&std::fs::read_to_string(project).expect("read grammar"))
            .expect("load grammar"),
    };
    let mut swaps = Vec::new();
    for p in pg_rules::phonetic_pairs::derive_phonetic_pairs(&grammar).pairs {
        swaps.push((p.from.clone(), p.to.clone()));
        if p.bidirectional {
            swaps.push((p.to, p.from));
        }
    }
    swaps.sort();
    swaps.dedup();
    swaps
}

fn sound_neighbour_swaps() -> Vec<(String, String)> {
    SOUND_NEIGHBOURS
        .iter()
        .flat_map(|(a, b)| {
            [
                (a.to_string(), b.to_string()),
                (b.to_string(), a.to_string()),
            ]
        })
        .collect()
}

/// One swap applied at a random place the word has `from`, as a segment-level change: a multigraph for a letter is two character edits. The word and swaps are compared in NFD, where the pair codes live; the result is NFC. `None` when no swap applies.
fn segment_typo(rng: &mut Rng, word: &str, swaps: &[(String, String)]) -> Option<String> {
    let nfd: Vec<char> = word.nfd().collect();
    let mut sites: Vec<(usize, usize)> = Vec::new();
    for (k, (from, _)) in swaps.iter().enumerate() {
        let from: Vec<char> = from.chars().collect();
        if from.is_empty() || from.len() > nfd.len() {
            continue;
        }
        for i in 0..=(nfd.len() - from.len()) {
            if nfd[i..i + from.len()] == from[..] {
                sites.push((k, i));
            }
        }
    }
    if sites.is_empty() {
        return None;
    }
    let (k, i) = sites[rng.below(sites.len())];
    let (from, to) = &swaps[k];
    let mut out: String = nfd[..i].iter().collect();
    out += to;
    out.extend(&nfd[i + from.chars().count()..]);
    Some(out.nfc().collect())
}

/// One recorded misspelling from the GiellaLT North Sami list.
struct RealTypo {
    typo: String,
    correct: String,
    tag: String,
}

/// Rows of `typo<TAB>correct<TAB>tag`; comment lines and rows without a tag column are dropped.
fn parse_real_typos(text: &str) -> Vec<RealTypo> {
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut f = l.split('\t');
            let (typo, correct) = (f.next()?, f.next()?);
            let tag = f.find(|t| t.starts_with('#'))?;
            (!typo.is_empty() && !correct.is_empty()).then(|| RealTypo {
                typo: typo.nfc().collect(),
                correct: correct.nfc().collect(),
                tag: tag.trim_start_matches('#').to_string(),
            })
        })
        .collect()
}

/// Tags of consonant gradation: k/p/t against g/b/d substitutions and both-consonant swaps, and the double-consonant tags.
fn is_gradation_tag(tag: &str) -> bool {
    [
        "kpt_get_gbd",
        "gbd_get_kpt",
        "both_kptc",
        "both_gbdz",
        "double_cons",
        "double_h_kptc",
    ]
    .iter()
    .any(|g| tag.contains(g))
}

/// Tags of a vowel substitution (`_subst1_vowel`).
fn is_vowel_tag(tag: &str) -> bool {
    tag.contains("_vowel")
}

/// The recorded list from `SPELLER_MEASURE_REAL_TYPOS`, else from the documented fetch step (`rust/tools/fetch-sme-typos.ps1`, pinned commit and checksum, never committed). `None` with a printed reason when it cannot be had, so the real stream skips and the run never fails on a missing network.
fn real_typos_from_env() -> Option<Vec<RealTypo>> {
    let path = match std::env::var("SPELLER_MEASURE_REAL_TYPOS") {
        Ok(p) => p,
        Err(_) => {
            let script =
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/fetch-sme-typos.ps1");
            let fetched = Command::new("pwsh")
                .args(["-NoProfile", "-File"])
                .arg(&script)
                .output();
            match fetched {
                Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .last()
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                Ok(o) => {
                    println!(
                        "real stream skipped: fetching the GiellaLT typo list failed: {}",
                        String::from_utf8_lossy(&o.stderr)
                    );
                    return None;
                }
                Err(e) => {
                    println!(
                        "real stream skipped: cannot run pwsh to fetch the GiellaLT typo list: {e}"
                    );
                    return None;
                }
            }
        }
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => Some(parse_real_typos(&text)),
        Err(e) => {
            println!("real stream skipped: cannot read {path}: {e}");
            None
        }
    }
}

/// The language the recorded typo list is in; the `real` stream runs only on a grammar with this language tag.
const REAL_TYPO_LANG: &str = "sme";

/// What a stream needs to make a typo for the grammar being measured.
struct Typist {
    own: Vec<(String, String)>,
    neighbours: Vec<(String, String)>,
    /// The pool of the `keyboard` stream.
    keyboard: SubstitutionPool,
}

impl Typist {
    /// The typo for `word` on a generated stream, or `None` when the stream has no change for it.
    fn typo(
        &self,
        stream: Stream,
        rng: &mut Rng,
        word: &[String],
        edits: u64,
        alphabet: &[String],
        pool: SubstitutionPool,
    ) -> Option<Vec<String>> {
        let text: String = word.concat();
        let swapped = |swaps: &[(String, String)], rng: &mut Rng| {
            segment_typo(rng, &text, swaps).map(|t| units(&t))
        };
        match stream {
            Stream::Uniform => {
                let mut t = one_edit(rng, word, alphabet, pool);
                if edits == 2 {
                    t = one_edit(rng, &t, alphabet, pool);
                }
                Some(t)
            }
            Stream::OwnPairs => swapped(&self.own, rng),
            Stream::Phonetic => swapped(&self.neighbours, rng),
            Stream::Mixed => {
                let t = swapped(&self.neighbours, rng)?;
                Some(if rng.below(2) == 0 {
                    t
                } else {
                    one_edit(rng, &t, alphabet, pool)
                })
            }
            Stream::Keyboard => {
                let mut t = one_edit(rng, word, alphabet, self.keyboard);
                if edits == 2 {
                    t = one_edit(rng, &t, alphabet, self.keyboard);
                }
                Some(t)
            }
            Stream::Real => None,
        }
    }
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
        let mut serve = Serve {
            child,
            stdin,
            stdout,
            next_id: 0,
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
    let mut tiers: Vec<Tier> = arms
        .iter()
        .map(|_| Tier {
            edits_applied_min: u64::MAX,
            ..Default::default()
        })
        .collect();
    let mut asked = 0;
    for case in cases {
        let original = &case.original;
        let chars = units(original);
        let mut typo = None;
        let tag = case.recorded.as_ref().map(|(_, t)| t.clone());
        for _ in 0..20 {
            let t: Vec<String> = match &case.recorded {
                Some((t, _)) => units(t),
                None => match typist.typo(stream, rng, &chars, edits, alphabet, pool) {
                    Some(t) => t,
                    None => {
                        tiers.iter_mut().for_each(|t| t.no_swap += 1);
                        break;
                    }
                },
            };
            if !t.is_empty()
                && osa(&chars, &t) as u64 == edits
                && !serve.accepted(&[t.concat().nfc().collect()])[0]
            {
                typo = Some(t.concat().nfc().collect::<String>());
                break;
            }
            if case.recorded.is_some() {
                break;
            }
        }
        let Some(typo) = typo else { continue };
        // The arms alternate who goes first, so load drift and warm-up fall on both equally.
        asked += 1;
        if asked % 250 == 0 {
            println!(
                "progress: {} edits {edits}: {asked} typos asked",
                stream.name()
            );
        }
        let mut order: Vec<usize> = (0..arms.len()).collect();
        order.rotate_left(asked % arms.len());
        for i in order {
            let (arm, tier) = (&arms[i], &mut tiers[i]);
            let started = Instant::now();
            let mut req = json!({"op":"suggest","word":typo,"maxEdits":edits,"timeoutMs":cfg.timeout_ms,"maxSuggestions":MAX_SUGGESTIONS});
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
            let a = arm_serves[i].ask(req);
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            record(tier, &a, ms, original, tag.as_deref(), asked);
        }
    }
    for tier in &mut tiers {
        tier.latencies_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    }
    tiers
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
    let split = cfg
        .counts
        .split
        .as_ref()
        .map(|p| split_types(&read_types(p), &cfg.counts));
    let (mut corpus, mut stems) = match (&split, words_path) {
        // Targets of a split come from its held-out words alone.
        (Some(_), _) => (Vec::new(), Vec::new()),
        (None, Some(p)) => (words_file(p), Vec::new()),
        (None, None) => project_words(project),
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
            .filter(|w| (cfg.min_len..=cfg.max_len).contains(&units(w).len()) && is_word_text(w))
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
    // The recorded list is North Sami: it makes no sense against another language's lexicon.
    let streams: Vec<Stream> = streams
        .iter()
        .copied()
        .filter(|s| *s != Stream::Real || lang == REAL_TYPO_LANG)
        .collect();
    let streams = &streams[..];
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
    let populations: Vec<(String, Vec<Case>, Vec<Case>)> = match &split {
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
    };
    let streams: Vec<Stream> = streams
        .iter()
        .copied()
        .filter(|s| *s != Stream::Real || real.is_some())
        .collect();
    let streams = &streams[..];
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
    }];
    if baseline_ok {
        arms.push(Arm {
            baseline: true,
            table: None,
            counts: None,
            weights: None,
        });
    }
    if cfg.table {
        match keyboard_table(cfg, lang) {
            Some(table) => arms.push(Arm {
                baseline: false,
                table: Some(table),
                counts: None,
                weights: None,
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
        });
    }
    if let Some(doc) = &counts_doc {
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
                counts: Some(doc.clone()),
                weights,
            });
        }
    }
    // One serve per arm, so no arm's word verdicts warm another's: a shared session lets whichever arm asks first pay for every verification and the rest read them from the verdict cache.
    let mut arm_serves: Vec<Serve> = arms.iter().map(|_| Serve::start(project)).collect();
    for (arm, arm_serve) in arms.iter().zip(&mut arm_serves) {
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
    let mut rows = Vec::new();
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
            for ((arm, e1), e2) in arms.iter().zip(e1s).zip(e2s) {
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
                    counts: arm.counts.as_ref().map(|_| {
                        arm.weights
                            .as_ref()
                            .and_then(|w| w.file_name())
                            .map_or(DEFAULT_WEIGHTS.to_string(), |f| {
                                format!("weights {}", f.to_string_lossy())
                            })
                    }),
                    population: population.clone(),
                    accepted_corpus: accepted.iter().filter(|(_, c)| *c).count(),
                    accepted_stem: accepted.iter().filter(|(_, c)| !*c).count(),
                    e1,
                    e2,
                    load_start: load_start.clone(),
                    load_end: load_one_minute(),
                });
            }
        }
    }
    rows
}

fn load_one_minute() -> String {
    std::fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|l| l.split_whitespace().next().map(str::to_string))
        .unwrap_or_else(|| "n/a".to_string())
}

/// Mean 1-based rank of the target over the requests that returned it, `-` when none did.
fn mean_rank(t: &Tier) -> String {
    if t.ranked == 0 {
        "-".to_string()
    } else {
        format!("{:.2}", t.rank_sum as f64 / t.ranked as f64)
    }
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

/// What marks a row that is not the main run.
fn arm_label(r: &GrammarRow) -> String {
    let arm = match (&r.table, &r.counts, r.baseline) {
        (Some(source), Some(weights), _) => format!(" [table {source}, counts, {weights}]"),
        (Some(source), None, _) => format!(" [table {source}]"),
        (None, Some(weights), _) => format!(" [counts, {weights}]"),
        (None, None, true) => " [phonetic: false]".to_string(),
        (None, None, false) => String::new(),
    };
    if r.population.is_empty() {
        arm
    } else {
        format!("{arm} ({} words)", r.population)
    }
}

/// One row of paired differences: the typos both arms answered, the mean top-1 difference with its 95% interval, each arm's top-1 standard error, top-5 typos gained and lost, and the p50 change; judged only when neither arm stopped on the deadline or the work cap for 2% or more of its requests.
fn paired_row(name: &str, stream: &str, edits: &str, a: &Tier, b: &Tier) -> String {
    let by_index: std::collections::HashMap<usize, &PerTypo> =
        a.per_typo.iter().map(|t| (t.0, t)).collect();
    let pairs: Vec<(&PerTypo, &PerTypo)> = b
        .per_typo
        .iter()
        .filter_map(|t| by_index.get(&t.0).map(|u| (*u, t)))
        .collect();
    let n = pairs.len() as f64;
    if pairs.is_empty() {
        return format!("| {name} | {stream} | {edits} | 0 | | | | | | | | no |\n");
    }
    let diffs: Vec<f64> = pairs
        .iter()
        .map(|(x, y)| 100.0 * (f64::from(u8::from(y.1)) - f64::from(u8::from(x.1))))
        .collect();
    let mean = diffs.iter().sum::<f64>() / n;
    let var = diffs.iter().map(|d| (d - mean).powi(2)).sum::<f64>() / (n - 1.0).max(1.0);
    let half = 1.96 * (var / n).sqrt();
    let se = |hits: usize, count: usize| {
        let p = hits as f64 / count.max(1) as f64;
        100.0 * (p * (1.0 - p) / count.max(1) as f64).sqrt()
    };
    let gained = pairs.iter().filter(|(x, y)| !x.2 && y.2).count();
    let lost = pairs.iter().filter(|(x, y)| x.2 && !y.2).count();
    let p50 = |t: &Tier| {
        let mut v: Vec<f64> = t.per_typo.iter().map(|t| t.3).collect();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        percentile(&v, 0.5)
    };
    let (p50a, p50b) = (p50(a), p50(b));
    let judged = is_judged(a, b);
    let per = |sum: u64, t: &Tier| sum / t.n.max(1) as u64;
    let tried = format!(
        "{} / {}, verified {} / {}",
        per(a.tried, a),
        per(b.tried, b),
        per(a.verified, a),
        per(b.verified, b)
    );
    format!(
        "| {name} | {stream} | {edits} | {} | {mean:+.1} ({:+.1} to {:+.1}) | {:.1} / {:.1} | {gained} / {lost} | {:+.1}% | {} / {} | {} | {} | {} |\n",
        pairs.len(),
        mean - half,
        mean + half,
        se(a.top1, a.n),
        se(b.top1, b.n),
        100.0 * (p50b - p50a) / p50a,
        pct(a.deadline + a.work_cap, a.n),
        pct(b.deadline + b.work_cap, b.n),
        b.made / b.n.max(1) as u64,
        tried,
        if judged { "yes" } else { "no" },
    )
}

/// For each run with a table, its numbers beside the same grammar, stream and edits without one: top-1, top-5, p50 and the deadline rate of both arms, which the arms measured request by request.
fn table_comparison(rows: &[GrammarRow]) -> String {
    let mut out = String::new();
    for with in rows
        .iter()
        .filter(|r| r.table.is_some() && r.counts.is_none())
    {
        let Some(without) = rows.iter().find(|r| {
            r.name == with.name
                && r.stream == with.stream
                && r.population == with.population
                && r.table.is_none()
                && r.counts.is_none()
                && !r.baseline
        }) else {
            continue;
        };
        for (label, a, b) in [("1", &without.e1, &with.e1), ("2", &without.e2, &with.e2)] {
            let p50 = |t: &Tier| percentile(&t.latencies_ms, 0.5);
            let (p50a, p50b) = (p50(a), p50(b));
            out += &format!(
                "| {} | {} | {} | {} | {} | {} | {} | {} | {:.0} | {:.0} | {:+.1}% | {} | {} |\n",
                with.name,
                with.stream.label(),
                label,
                b.n,
                pct(a.top1, a.n),
                pct(b.top1, b.n),
                pct(a.top5, a.n),
                pct(b.top5, b.n),
                p50a,
                p50b,
                100.0 * (p50b - p50a) / p50a,
                pct(a.deadline, a.n),
                pct(b.deadline, b.n),
            );
        }
    }
    if out.is_empty() {
        return out;
    }
    out += "\n### Paired differences, with table minus without\n\n| grammar | stream | edits | paired typos | top-1 diff pts (95% CI) | top-1 SE of each arm | top-5 gained / lost | p50 change | stopped on deadline or work cap (without / with) | edits made per request (with) | tried per request (without / with) | judged |\n|---|---|---|---|---|---|---|---|---|---|---|---|\n";
    for with in rows
        .iter()
        .filter(|r| r.table.is_some() && r.counts.is_none())
    {
        let Some(without) = rows.iter().find(|r| {
            r.name == with.name
                && r.stream == with.stream
                && r.population == with.population
                && r.table.is_none()
                && r.counts.is_none()
                && !r.baseline
        }) else {
            continue;
        };
        for (label, a, b) in [("1", &without.e1, &with.e1), ("2", &without.e2, &with.e2)] {
            out += &paired_row(
                &format!("{} {}", with.name, with.table.as_deref().unwrap_or("")),
                &with.stream.label(),
                label,
                a,
                b,
            );
        }
    }
    format!(
        "\n## Keyboard cost table against none\n\nEach typo was asked of every arm back to back, in rotating order, each arm in its own `serve` session (a shared session lets the arm that asks first pay for every verification and the rest read them from the verdict cache), once without a `costTable` and once with the table of the layout the `keyboard` stream types on (QWERTY: en-windows; AZERTY: fr-windows; Northern Sami: se-windows; no table for Tamil99). Judge a row only when both deadline rates are about 0%: a search the deadline cut short loses candidates in a load-dependent way.\n\n| grammar | stream | edits | typos | top-1 without | top-1 with | top-5 without | top-5 with | p50 ms without | p50 ms with | p50 change | deadline without | deadline with |\n|---|---|---|---|---|---|---|---|---|---|---|---|---|\n{out}"
    )
}

/// Hits of one arm per typo index: `(top-1, top-5)`.
fn hits(t: &Tier) -> std::collections::HashMap<usize, (bool, bool)> {
    t.per_typo.iter().map(|p| (p.0, (p.1, p.2))).collect()
}

/// A paired comparison of one hit measure over the typos both arms answered: how many got better, how many worse, the mean difference in points with its 95% interval (normal, from the paired differences), and the smallest true difference this sample could show at 95% confidence and 80% power, `(1.96 + 0.84) * sqrt(discordant share / n)`.
fn paired_counts(a: &[bool], b: &[bool]) -> (usize, usize, f64, f64, f64, f64) {
    let n = a.len() as f64;
    let better = a.iter().zip(b).filter(|(x, y)| !**x && **y).count();
    let worse = a.iter().zip(b).filter(|(x, y)| **x && !**y).count();
    let mean = 100.0 * (better as f64 - worse as f64) / n.max(1.0);
    // Variance of the paired difference: E[d^2] - mean^2, with d in {-1, 0, 1}.
    let var = ((better + worse) as f64 / n.max(1.0)
        - ((better as f64 - worse as f64) / n.max(1.0)).powi(2))
        * n
        / (n - 1.0).max(1.0);
    let half = 196.0 * (var / n.max(1.0)).sqrt();
    let mdd = 280.0 * (((better + worse) as f64 / n.max(1.0)) / n.max(1.0)).sqrt();
    (better, worse, mean, mean - half, mean + half, mdd)
}

/// For each counts run, its numbers beside the same grammar, stream, population and edits without counts, both arms asked each typo back to back: top-1 and top-5 as counts and percentages, the paired comparison, requests with no suggestion, and time per request p50 and p95.
fn counts_comparison(rows: &[GrammarRow]) -> String {
    let mut lines = String::new();
    let mut detectable = String::new();
    for with in rows.iter().filter(|r| r.counts.is_some()) {
        let Some(without) = rows.iter().find(|r| {
            r.name == with.name
                && r.stream == with.stream
                && r.population == with.population
                && r.table.is_none()
                && r.counts.is_none()
                && !r.baseline
        }) else {
            continue;
        };
        let stream = format!(
            "{}{}{}",
            with.stream.label(),
            match &with.table {
                Some(source) => format!(" [table {source}, {}]", with.counts.as_deref().unwrap()),
                None => format!(" [{}]", with.counts.as_deref().unwrap()),
            },
            if with.population.is_empty() {
                String::new()
            } else {
                format!(" ({} words)", with.population)
            }
        );
        for (label, a, b) in [("1", &without.e1, &with.e1), ("2", &without.e2, &with.e2)] {
            if a.n == 0 && b.n == 0 {
                continue;
            }
            let (ha, hb) = (hits(a), hits(b));
            let mut idx: Vec<usize> = ha.keys().filter(|k| hb.contains_key(k)).copied().collect();
            idx.sort_unstable();
            let n = idx.len();
            let top1 = paired_counts(
                &idx.iter().map(|i| ha[i].0).collect::<Vec<_>>(),
                &idx.iter().map(|i| hb[i].0).collect::<Vec<_>>(),
            );
            let top5 = paired_counts(
                &idx.iter().map(|i| ha[i].1).collect::<Vec<_>>(),
                &idx.iter().map(|i| hb[i].1).collect::<Vec<_>>(),
            );
            let ms = |t: &Tier, p: f64| {
                let mut v: Vec<f64> = t.per_typo.iter().map(|x| x.3).collect();
                v.sort_by(|x, y| x.partial_cmp(y).unwrap());
                percentile(&v, p)
            };
            let cell = |hits: usize, t: &Tier| format!("{hits} ({})", pct(hits, t.n));
            let paired = |p: (usize, usize, f64, f64, f64, f64)| {
                format!(
                    "{} / {} ({:+.1} to {:+.1}), {:+.1}",
                    p.0, p.1, p.3, p.4, p.2
                )
            };
            lines += &format!(
                "| {} | {stream} | {label} | {n} | {} | {} | {} | {} | {} | {} | {} / {} | {:.0} / {:.0} | {:.0} / {:.0} |\n",
                with.name,
                cell(a.top1, a),
                cell(b.top1, b),
                cell(a.top5, a),
                cell(b.top5, b),
                paired(top1),
                paired(top5),
                a.no_answer,
                b.no_answer,
                ms(a, 0.5),
                ms(b, 0.5),
                ms(a, 0.95),
                ms(b, 0.95),
            );
            detectable += &format!(
                "| {} | {stream} | {label} | {n} | {:.1} | {:.1} |\n",
                with.name, top1.5, top5.5
            );
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "\n## Counts against none (#1389)\n\nArm A has no counts and no keyboard cost table. Arm B holds the counts document, any named weights file, and (when `SPELLER_MEASURE_COUNTS_TABLE=1`) the keyboard `costTable`; every other request field is the same. Each typo was asked of every arm back to back, in rotating order, each arm in its own `serve` session started and warmed before the first measured request. `top-1` and `top-5` are counts of typos with the target at rank 1 or in the first 5, with the percentage of that arm's answered typos. In the paired columns the first number is the typos that hit with counts and missed without (better), the second the reverse (worse), then the 95% interval of the mean difference in points (B minus A), then the mean. `no answer` is requests that returned no suggestion. Times are per request.\n\n| grammar | stream | edits | paired typos | A top-1 | B top-1 | A top-5 | B top-5 | top-1 better / worse (95% CI), diff | top-5 better / worse (95% CI), diff | no answer A / B | p50 ms A / B | p95 ms A / B |\n|---|---|---|---|---|---|---|---|---|---|---|---|---|\n{lines}\n### Smallest difference each sample could show\n\nPoints of true top-1 or top-5 difference that a paired sample of this size and this discordance would detect with 95% confidence and 80% power: `2.8 * sqrt(discordant share / n)`.\n\n| grammar | stream | edits | paired typos | top-1 | top-5 |\n|---|---|---|---|---|---|\n{detectable}"
    )
}

/// The one-edit and two-edit shares of the recorded misspellings that were drawn, as a table: figures only. They set the mix of a mixed-tier test of `edit2_offset` (#1384).
fn edit_shares_table() -> String {
    let info = edit_shares_info().lock().unwrap();
    if info.is_empty() {
        return String::new();
    }
    format!(
        "\n## Edit tiers of the recorded misspellings (#1384)\n\nRecorded misspellings drawn for the run, by optimal-string-alignment distance from the correct word.\n\n| grammar | population | recorded | one edit | two edits | three or more |\n|---|---|---|---|---|---|\n{}\n",
        info.join("\n")
    )
}

/// True when neither arm stopped on deadline or work cap for 2% or more of its requests.
fn is_judged(a: &Tier, b: &Tier) -> bool {
    let stopped = |t: &Tier| (t.deadline + t.work_cap) as f64 / t.n.max(1) as f64;
    stopped(a) < 0.02 && stopped(b) < 0.02
}

/// The per-row weights verdicts (#1384): each weights file against the counts arm with the default weights, same typos, same table.
fn weights_verdicts(rows: &[GrammarRow], part: Part) -> String {
    let mut out = String::new();
    let paired_cell = |p: (usize, usize, f64, f64, f64, f64)| {
        format!(
            "{} / {} ({:+.1} to {:+.1}), {:+.1} [{:.1}]",
            p.0, p.1, p.3, p.4, p.2, p.5
        )
    };
    for with in rows
        .iter()
        .filter(|r| r.counts.as_deref().is_some_and(|c| c != DEFAULT_WEIGHTS))
    {
        let Some(base) = rows.iter().find(|r| {
            r.name == with.name
                && r.stream == with.stream
                && r.population == with.population
                && r.table == with.table
                && r.counts.as_deref() == Some(DEFAULT_WEIGHTS)
        }) else {
            continue;
        };
        for (label, a, b) in [("1", &base.e1, &with.e1), ("2", &base.e2, &with.e2)] {
            if a.n == 0 || b.n == 0 {
                continue;
            }
            let (ha, hb) = (hits(a), hits(b));
            let mut idx: Vec<usize> = ha.keys().filter(|k| hb.contains_key(k)).copied().collect();
            if idx.is_empty() {
                continue;
            }
            idx.sort_unstable();
            let col = |h: &std::collections::HashMap<usize, (bool, bool)>, five: bool| {
                idx.iter()
                    .map(|i| if five { h[i].1 } else { h[i].0 })
                    .collect::<Vec<_>>()
            };
            let top1 = paired_counts(&col(&ha, false), &col(&hb, false));
            let top5 = paired_counts(&col(&ha, true), &col(&hb, true));
            let (decision, verdict) = if is_judged(a, b) {
                verdict(part, top1.2, top1.3, top1.5, top5.2, top5.5)
            } else {
                (
                    if part == Part::Report {
                        "report"
                    } else {
                        "tune"
                    },
                    "INCONCLUSIVE (deadline/work cap >= 2%)",
                )
            };
            out += &format!(
                "| {} | {}{} | {label} | {} | {} | {} | {} | {decision} | {verdict} |\n",
                with.name,
                with.stream.label(),
                if with.population.is_empty() {
                    String::new()
                } else {
                    format!(" ({} words)", with.population)
                },
                with.counts.as_deref().unwrap(),
                idx.len(),
                paired_cell(top1),
                paired_cell(top5),
            );
        }
    }
    if out.is_empty() {
        return out;
    }
    format!(
        "\n## Weights verdicts (#1384)\n\nPer-row comparison of each weights file against the counts arm with the default weights (same typos, same table). Each paired column gives better / worse, the 95% interval of the mean difference in points, the mean, and the row's smallest detectable difference `[MDD]`. **Rule (per row): a row emits `VERDICT SHIP` only on the report split when neither arm stopped on deadline or work cap for 2% or more of its requests (else `INCONCLUSIVE`), its top-1 gain is at least one MDD (95% paired interval excludes 0), and its top-5 is not worse by more than one top-5 MDD.** On the tune split a row only names a candidate. Cross-cell tie-breaking nearest the default (within one MDD of the best) and the `keyboard` + `real` gate are applied when comparing rows in the sweep report.\n\n| grammar | stream | edits | arm | paired typos | top-1 better / worse (95% CI), diff [MDD] | top-5 better / worse (95% CI), diff [MDD] | split | verdict |\n|---|---|---|---|---|---|---|---|---|\n{out}"
    )
}

/// The verdict of one row: the split it was read on, and ship/hold on report or candidate/no-gain on tune.
fn verdict(
    part: Part,
    top1: f64,
    ci_lo1: f64,
    mdd1: f64,
    top5: f64,
    mdd5: f64,
) -> (&'static str, &'static str) {
    let clears = top1 > 0.0 && ci_lo1 > 0.0 && top1 >= mdd1 && top5 >= -mdd5;
    match (part, clears) {
        (Part::Report, true) => ("report", "VERDICT SHIP"),
        (Part::Report, false) => ("report", "VERDICT HOLD"),
        (Part::Tune, true) => ("tune", "candidate (decide on report)"),
        (Part::Tune, false) => ("tune", "no gain of one MDD"),
    }
}

/// The split figures the counts runs recorded, as a table: figures only.
fn counts_header(cfg: &CountsCfg) -> String {
    let info = counts_info().lock().unwrap();
    if info.is_empty() {
        return String::new();
    }
    format!(
        "\n## Split behind the counts runs (#1389)\n\nEvery word type of the language's list has its tokens dealt to training or held out by a seed and the word alone; typo targets are drawn from held-out words only, `unseen` when no token of the word is in training and `seen` when some are. Held-out types are dealt to a tuning part or the report part; the targets of this run are from the part named. Seed {}, {}% of tokens held out, {}% of held-out types in the tuning part.\n\n| grammar | training tokens | training types / held-out types | held-out tokens | targets from | held-out types in tune part / report part | accepted targets |\n|---|---|---|---|---|---|---|\n{}\n",
        cfg.split_seed,
        cfg.held_out_pct,
        cfg.tune_pct,
        info.join("\n")
    )
}

fn render(rows: &[GrammarRow], cfg: &Config) -> String {
    let cores = std::thread::available_parallelism().map_or(0, |n| n.get());
    let mut out = format!(
        "# Speller measurement (#1059)\n\nCounts and timings only; no word forms. Measured on the PanGloss main commit `{}` (this branch's merge base). Grammars are measured one at a time against `pangloss serve` defaults, on a {cores}-core host that was not idle: the `load` column is the 1-minute load average when that grammar started and finished, and absolute ms are inflated by it. Seed {}, request timeout {} ms, at most {MAX_SUGGESTIONS} suggestions, one warm-up request per grammar so the screen is built, uniform typo weights except the `keyboard` stream. An edit is one unit, a base letter with its marks (a Tamil consonant with its pulli is one unit), and the distance is counted over units (#1351). `mean rank` is the mean 1-based rank of the target over the requests that returned it.\n\n- Streams: `keyboard` slips a key for a neighbour on a hand-written QWERTY, AZERTY, Tamil99 or Northern Sami (`se`) adjacency fixture (Tamil99 for a `tam` grammar, `se` for `sme`, else QWERTY, or `SPELLER_MEASURE_KEYBOARD`), written independently of any cost-table builder (Tamil99 slips cover consonants, vowels, the vowel signs ா ி ீ ு ூ ெ ே ை and the length mark ௗ, which with them also stand for the two-part vowels ொ ோ ௌ, each an NFD pair of units); `uniform` is the control; `own-pairs` swaps by the grammar's own phonetic pairs (a coverage ceiling); `phonetic` swaps by a test-only table of sound neighbours whose digraph and doubled-vowel rows (sh, ch, ph, th, kh, ng, aa, ee, oo) overlap the grammar's multigraph and geminate pair sources and whose sources are: {SOUND_NEIGHBOUR_SOURCES}; `mixed` is a phonetic swap, half the time plus a uniform edit; `real` replays recorded North Sami misspellings and runs only on a grammar tagged `sme`. A multigraph swap is two character edits, so at edits 1 the `phonetic`, `own-pairs` and `mixed` rows hold only single-character swaps. `no swap` counts words the stream had no applicable change for (no typo made); it is the part of the sample that did not shrink silently.\n- `deadline`: the search stopped on the request timeout. `more behind`: it stopped incomplete for another reason, in practice a full suggestion list with more candidates behind it. A search that neither stopped is complete.\n- `screen rejection` is screened-out over candidates reached before the search stopped, including case and diacritic candidates; on a search the deadline cut short it describes the cheap prefix of the candidate order.\n- `budget p50` compares the p50 with the #919 budget (E1 0.3 s, E2 1 s); with the timeout above the budget, a deadline-bound search is distinguishable from a slow one.\n\n",
        main_commit(), cfg.seed, cfg.timeout_ms
    );
    out += "| grammar | stream | edits | accepted words (corpus/stem) | typos | no swap | top-1 | top-5 | mean rank | p50 ms | p99 ms | deadline | more behind | skipped | screen used | screen unavailable | screen refused | screen rejection | budget p50 | load |\n|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|\n";
    let stream_label = |r: &GrammarRow| format!("{}{}", r.stream.label(), arm_label(r));
    for r in rows {
        for (label, t, budget) in [("1", &r.e1, BUDGET_E1_MS), ("2", &r.e2, BUDGET_E2_MS)] {
            let p50 = percentile(&t.latencies_ms, 0.5);
            out += &format!(
                "| {} | {} | {} | {} ({}/{}) | {} | {} | {} | {} | {} | {:.0} | {:.0} | {} | {} | {} | {}/{} | {} | {} | {} | {} (<= {:.0}) | {} to {} |\n",
                r.name, stream_label(r), label, r.accepted_corpus + r.accepted_stem, r.accepted_corpus, r.accepted_stem, t.n, t.no_swap,
                pct(t.top1, t.n), pct(t.top5, t.n), mean_rank(t), p50, percentile(&t.latencies_ms, 0.99),
                pct(t.deadline, t.n), pct(t.more_behind, t.n), t.skipped, t.screen_used, t.n, t.unavailable_at.len(), t.screen_refused,
                pct(t.screened_out as usize, t.tried as usize),
                if p50 <= budget { "pass" } else { "miss" }, budget, r.load_start, r.load_end
            );
        }
    }
    out += "\n## Tier counters and the tier that found the word\n\nPer request totals: candidates tried, screened out, verified (from the suggest reply); `found by` counts top-5 hits by the kind and edits of the suggestion that matched.\n\n| grammar | stream | edits | tried | screened out | verified | found by |\n|---|---|---|---|---|---|---|\n";
    for r in rows {
        for (label, t) in [("1", &r.e1), ("2", &r.e2)] {
            let found: Vec<String> = t.found_by.iter().map(|(k, n)| format!("{k} {n}")).collect();
            out += &format!(
                "| {} | {} | {label} | {} | {} | {} | {} |\n",
                r.name,
                stream_label(r),
                t.tried,
                t.screened_out,
                t.verified,
                found.join(", ")
            );
        }
    }
    for r in rows.iter().filter(|r| r.stream == Stream::Real) {
        out += &format!("\n## Real misspellings by error group: {}{}\n\nGradation is consonant gradation (kpt/gbd and double-consonant tags); vowel substitution is the `_vowel` tags. Both are also in the per-tag table below.\n\n| edits | group | typos | top-1 | top-5 |\n|---|---|---|---|---|\n", r.name, arm_label(r));
        for (label, t) in [("1", &r.e1), ("2", &r.e2)] {
            for (group, test) in [
                ("gradation", is_gradation_tag as fn(&str) -> bool),
                ("vowel substitution", is_vowel_tag as fn(&str) -> bool),
            ] {
                let mut c = [0usize; 3];
                for (_, v) in t.by_tag.iter().filter(|(k, _)| test(k)) {
                    c.iter_mut().zip(v).for_each(|(a, b)| *a += b);
                }
                out += &format!(
                    "| {label} | {group} | {} | {} | {} |\n",
                    c[0],
                    pct(c[1], c[0]),
                    pct(c[2], c[0])
                );
            }
        }
        out += &format!("\n## Real misspellings by error tag: {}{}\n\n| edits | tag | typos | top-1 | top-5 |\n|---|---|---|---|---|\n", r.name, arm_label(r));
        for (label, t) in [("1", &r.e1), ("2", &r.e2)] {
            for (tag, [n, top1, top5]) in &t.by_tag {
                out += &format!(
                    "| {label} | {tag} | {n} | {} | {} |\n",
                    pct(*top1, *n),
                    pct(*top5, *n)
                );
            }
        }
    }
    out += &table_comparison(rows);
    out += &counts_comparison(rows);
    out += &weights_verdicts(rows, cfg.counts.part);
    out += &edit_shares_table();
    out += &counts_header(&cfg.counts);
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
fn screen_works(r: &GrammarRow, edit_one: bool, edit_two: bool) -> bool {
    if r.stream != Stream::Uniform {
        return true;
    }
    [(&r.e1, edit_one), (&r.e2, edit_two)]
        .iter()
        .filter(|(_, run)| *run)
        .map(|(t, _)| t)
        .all(|t| {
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
        baseline: true,
        keyboard: Some("qwerty".to_string()),
        table: true,
        unit_table: false,
        edit_one: true,
        edit_two: true,
        max_candidates: 0,
        counts: CountsCfg::default(),
    };
    let real = parse_real_typos(
        "# comment\nkt\tkat\t#_del1\nkaat\tkat\t#_add1\ntkaa\ttaka\t#_trans\nnone\ttaka\n",
    );
    assert_eq!(real.len(), 3, "rows without a tag are dropped");
    let rows = measure(
        "fixture",
        &grammar,
        Some(&words),
        &cfg,
        uniform_pool,
        &[
            Stream::Uniform,
            Stream::OwnPairs,
            Stream::Phonetic,
            Stream::Mixed,
            Stream::Real,
            Stream::Keyboard,
        ],
        Some(&real),
        "sme",
    );
    let by = |s: Stream| rows.iter().find(|r| r.stream == s).unwrap();
    let row = by(Stream::Uniform);
    assert_eq!(row.accepted_corpus, 6, "every fixture word is accepted");
    assert!(row.e1.n > 0 && row.e2.n > 0);
    assert!(
        screen_works(row, true, true),
        "the screen backs every E1 answer"
    );
    assert!(by(Stream::Real).e1.n > 0, "recorded typos are replayed");
    assert!(by(Stream::Real).e1.by_tag.contains_key("_del1"));
    // The fixture alphabet is a, t, k: only the independent table swaps (t/d, k/g, aa/a make words outside it, so are not rejected by the grammar).
    assert!(by(Stream::Phonetic).e1.n + by(Stream::Phonetic).e2.n > 0);
    assert!(by(Stream::Keyboard).e1.n > 0, "keyboard slips make typos");
    assert!(render(&rows, &cfg).contains("| fixture | uniform | 1 |"));
    // The table arm asks the same typos as the main arm, so both count the same requests.
    let with = rows
        .iter()
        .find(|r| r.stream == Stream::Keyboard && r.table.is_some())
        .expect("a table arm runs");
    assert_eq!(with.table.as_deref(), Some("cldr:en-t-k0-windows"));
    assert_eq!(with.e1.n, by(Stream::Keyboard).e1.n);
    assert!(render(&rows, &cfg).contains("## Keyboard cost table against none"));
}

#[test]
fn tamil99_has_no_table_arm_and_has_sign_keys() {
    let cfg = Config {
        accepted_words: 6,
        min_len: 3,
        max_len: 14,
        timeout_ms: 5000,
        seed: 7,
        baseline: false,
        keyboard: None,
        table: true,
        unit_table: false,
        edit_one: true,
        edit_two: true,
        max_candidates: 0,
        counts: CountsCfg::default(),
    };
    assert!(keyboard_table(&cfg, "tam").is_none());
    assert!(keyboard_table(&cfg, "swh").is_some());
    // Vowel signs and the parts of two-part vowels slip to the sign of the key beside their vowel's.
    for sign in [
        '\u{0BBE}', '\u{0BBF}', '\u{0BC0}', '\u{0BC1}', '\u{0BC2}', '\u{0BC6}', '\u{0BC7}',
        '\u{0BC8}', '\u{0BD7}',
    ] {
        let slips = adjacent_pool("tamil99", Some(&sign.to_string()));
        assert!(!slips.is_empty(), "{sign:?} has no neighbour");
    }
    assert!(near("tamil99", '\u{0BC6}').contains(&'\u{0BC7}'));
}

#[test]
fn segment_typo_swaps_a_multigraph_as_one_segment() {
    let swaps = vec![("ch".to_string(), "k".to_string())];
    let mut rng = Rng(1);
    let t = segment_typo(&mut rng, "mache", &swaps).unwrap();
    assert_eq!(t, "make");
    assert_eq!(osa(&units("mache"), &units(&t)), 2);
    assert!(segment_typo(&mut rng, "mate", &swaps).is_none());
}

#[test]
fn own_swaps_come_from_the_grammar_pairs() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR"));
    // The fixture grammar has no phonological rules or multigraphs, so it states no pairs.
    assert!(own_swaps(&data.join("tests/data/speller_measure_fixture.xml")).is_empty());
}

#[test]
fn overlap_rows_are_in_the_table() {
    for o in OVERLAPS_OWN_SOURCES {
        assert!(SOUND_NEIGHBOURS.iter().any(|(a, _)| a == o), "{o}");
    }
}

#[test]
fn real_stream_runs_only_on_the_sme_tag() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR"));
    let grammar = data.join("tests/data/speller_measure_fixture.xml");
    let words = data.join("tests/data/speller_measure_fixture_words.txt");
    let cfg = Config {
        accepted_words: 6,
        min_len: 3,
        max_len: 14,
        timeout_ms: 5000,
        seed: 7,
        baseline: false,
        keyboard: None,
        table: false,
        unit_table: false,
        edit_one: true,
        edit_two: true,
        max_candidates: 0,
        counts: CountsCfg::default(),
    };
    let real = parse_real_typos("kt\tkat\t#_del1\n");
    let rows = measure(
        "other",
        &grammar,
        Some(&words),
        &cfg,
        uniform_pool,
        &[Stream::Uniform, Stream::Real],
        Some(&real),
        "swh",
    );
    assert_eq!(rows.len(), 1, "no real row for another language");
}

/// The adjacency fixture, read as a typist sees it.
fn near(layout: &str, key: char) -> Vec<char> {
    adjacency()[layout][&key].clone()
}

#[test]
fn units_keep_a_tamil_consonant_with_its_pulli() {
    // கப்பல் is four units: க, ப், ப, ல்.
    let word = "\u{0B95}\u{0BAA}\u{0BCD}\u{0BAA}\u{0BB2}\u{0BCD}";
    assert!(is_word_text(word), "a word with a pulli is kept");
    assert_eq!(units(word).len(), 4);
    // Losing a consonant with its pulli is one edit, not two (#1351).
    let typo = "\u{0B95}\u{0BAA}\u{0BB2}\u{0BCD}";
    assert_eq!(osa(&units(word), &units(typo)), 1);
    // A precomposed letter and its decomposition are the same unit.
    assert_eq!(units("\u{00E9}"), units("e\u{0301}"));
}

#[test]
fn adjacency_fixture_is_symmetric_and_has_the_three_layouts() {
    for layout in ["qwerty", "azerty", "tamil99", "se"] {
        let table = &adjacency()[layout];
        assert!(table.len() >= 26 || layout == "tamil99", "{layout}");
        for (key, near) in table {
            assert!(
                !near.contains(key),
                "{layout} {key} is not its own neighbour"
            );
            for n in near {
                assert!(
                    table[n].contains(key),
                    "{layout}: {key} and {n} touch one way only"
                );
            }
        }
    }
    // Written down from the physical boards: the keys that differ between QWERTY and AZERTY.
    assert!(near("qwerty", 'a').contains(&'q') && !near("qwerty", 'a').contains(&'e'));
    assert!(near("azerty", 'a').contains(&'z') && near("azerty", 'a').contains(&'q'));
    assert!(near("tamil99", '\u{0B95}').contains(&'\u{0BAA}'));
}

#[test]
fn keyboard_pool_slips_to_a_touching_key_and_keeps_marks() {
    assert_eq!(adjacent_pool("qwerty", Some("g")).len(), 6);
    let grounded: HashSet<String> = near("qwerty", 'g').iter().map(char::to_string).collect();
    for (u, _) in adjacent_pool("qwerty", Some("g")) {
        assert!(grounded.contains(&u));
    }
    // A Tamil consonant with its pulli slips to a neighbour consonant with the same pulli.
    let ka = units("\u{0B95}\u{0BCD}").remove(0);
    let slips = adjacent_pool("tamil99", Some(&ka));
    assert!(!slips.is_empty());
    assert!(slips.iter().all(|(u, _)| u.ends_with('\u{0BCD}')));
    // A key the layout does not have falls back to uniform in `pick`.
    let alphabet = vec!["x".to_string(), "y".to_string()];
    let mut rng = Rng(3);
    assert!(pick(
        &mut rng,
        qwerty_pool(Some("\u{0B95}"), &alphabet),
        &alphabet,
        None
    )
    .is_some());
}

#[test]
fn keyboard_edits_are_one_unit_apart_and_a_substitution_touches() {
    let word = units("katat");
    let alphabet = units("katg");
    let mut seen_sub = false;
    for seed in 0..200u64 {
        let mut rng = Rng(seed);
        let t = one_edit(&mut rng, &word, &alphabet, qwerty_pool);
        if t.len() == word.len() && osa(&word, &t) == 1 {
            // A substitution: the unit that changed is a neighbour of the unit it replaced.
            if let Some(i) = (0..t.len()).find(|i| t[*i] != word[*i]) {
                let from = word[i].chars().next().unwrap();
                if !near("qwerty", from).contains(&t[i].chars().next().unwrap()) {
                    // Only a transposition changes two places; a single changed place must touch.
                    assert!((i + 1 < t.len()) && t[i] == word[i + 1], "seed {seed}");
                } else {
                    seen_sub = true;
                }
            }
        }
    }
    assert!(seen_sub);
}

#[test]
fn keyboard_stream_repeats_its_numbers_for_a_seed() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR"));
    let grammar = data.join("tests/data/speller_measure_fixture.xml");
    let words = data.join("tests/data/speller_measure_fixture_words.txt");
    let run = |seed: u64, keyboard: Option<&str>| {
        let cfg = Config {
            accepted_words: 6,
            min_len: 3,
            max_len: 14,
            timeout_ms: 5000,
            seed,
            baseline: false,
            keyboard: keyboard.map(str::to_string),
            table: false,
            unit_table: false,
            edit_one: true,
            edit_two: true,
            max_candidates: 0,
            counts: CountsCfg::default(),
        };
        measure(
            "fixture",
            &grammar,
            Some(&words),
            &cfg,
            uniform_pool,
            &[Stream::Uniform, Stream::Keyboard],
            None,
            "swh",
        )
        .iter()
        .flat_map(|r| {
            [&r.e1, &r.e2].map(|t| (t.n, t.top1, t.top5, t.rank_sum, t.ranked, t.no_swap))
        })
        .collect::<Vec<_>>()
    };
    let first = run(11, None);
    assert_eq!(first, run(11, None), "the same seed gives the same numbers");
    assert!(first.iter().any(|t| t.0 > 0));
    // Another layout is still a valid run.
    assert!(run(11, Some("azerty")).iter().any(|t| t.0 > 0));
}

/// 2,000 invented word types with counts 1 to 40.
fn invented_types() -> Vec<(String, u64)> {
    (0..2000u64)
        .map(|i| (format!("w{i:04}x"), 1 + (i * 7919) % 40))
        .collect()
}

#[test]
fn split_repeats_and_deals_every_token_once() {
    let types = invented_types();
    let cfg = CountsCfg::default();
    let a = split_types(&types, &cfg);
    let b = split_types(&types, &cfg);
    assert_eq!(
        (&a.train, &a.unseen, &a.seen),
        (&b.train, &b.unseen, &b.seen),
        "the same seed gives the same split"
    );
    let total: u64 = types.iter().map(|(_, c)| c).sum();
    let train: u64 = a.train.iter().map(|(_, c)| c).sum();
    assert_eq!(train + a.held_tokens, total, "every token is dealt once");
    let share = 100.0 * a.held_tokens as f64 / total as f64;
    assert!((share - 20.0).abs() < 2.0, "held-out share {share}");
    let other = split_types(
        &types,
        &CountsCfg {
            split_seed: 7,
            ..cfg.clone()
        },
    );
    assert_ne!(a.train, other.train, "another seed gives another split");
    // File order does not matter.
    let mut reversed = types.clone();
    reversed.reverse();
    assert_eq!(a.train.len(), split_types(&reversed, &cfg).train.len());
}

#[test]
fn tune_and_report_targets_share_no_word_and_seen_has_a_training_token() {
    let types = invented_types();
    let tune = split_types(
        &types,
        &CountsCfg {
            part: Part::Tune,
            ..CountsCfg::default()
        },
    );
    let report = split_types(&types, &CountsCfg::default());
    let targets =
        |s: &Split| -> HashSet<String> { s.unseen.iter().chain(&s.seen).cloned().collect() };
    let (t, r) = (targets(&tune), targets(&report));
    assert!(!t.is_empty() && !r.is_empty());
    assert!(
        t.is_disjoint(&r),
        "a word is a tuning or a report target, never both"
    );
    assert_eq!(tune.tune_types + tune.report_types, tune.held_types);
    assert_eq!(t.len(), tune.tune_types);
    assert_eq!(r.len(), report.report_types);
    let train: HashMap<&str, u64> = report.train.iter().map(|(w, c)| (w.as_str(), *c)).collect();
    assert!(report
        .unseen
        .iter()
        .all(|w| !train.contains_key(w.as_str())));
    assert!(report.seen.iter().all(|w| train.contains_key(w.as_str())));
    assert!(!report.unseen.is_empty() && !report.seen.is_empty());
    // A target is a held-out word: it has at least one token in the list.
    let listed: HashSet<&str> = types.iter().map(|(w, _)| w.as_str()).collect();
    assert!(r.iter().all(|w| listed.contains(w.as_str())));
}

#[test]
fn types_are_read_from_tsv_and_json() {
    let dir = std::env::temp_dir().join(format!("speller-measure-types-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let tsv = dir.join("types.txt");
    std::fs::write(&tsv, "form\tcount\nbb\t3\naa\t2\nbb\t1\nnocount\n").unwrap();
    assert_eq!(
        read_types(&tsv),
        vec![("aa".to_string(), 2), ("bb".to_string(), 4)]
    );
    let json = dir.join("types.json");
    std::fs::write(&json, r#"{"cc": 2.4, "dd": 0.2}"#).unwrap();
    assert_eq!(
        read_types(&json),
        vec![("cc".to_string(), 2), ("dd".to_string(), 1)]
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn paired_counts_match_a_worked_example() {
    // 10 typos: 3 better, 1 worse, 6 the same.
    let a = [
        false, false, false, true, true, true, false, true, false, true,
    ];
    let b = [
        true, true, true, false, true, true, false, true, false, true,
    ];
    let (better, worse, mean, lo, hi, mdd) = paired_counts(&a, &b);
    assert_eq!((better, worse), (3, 1));
    assert!((mean - 20.0).abs() < 1e-9);
    assert!(lo < mean && mean < hi);
    // mdd = 2.8 * sqrt(0.4 / 10) in points
    assert!((mdd - 280.0 * (0.04f64).sqrt()).abs() < 1e-9);
    assert_eq!(paired_counts(&a, &a).0, 0);
}

#[test]
fn counts_arm_runs_on_held_out_words_of_the_fixture() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR"));
    let grammar = data.join("tests/data/speller_measure_fixture.xml");
    let dir = std::env::temp_dir().join(format!("speller-measure-counts-{}", std::process::id()));
    let cfg = Config {
        accepted_words: 6,
        min_len: 3,
        max_len: 14,
        timeout_ms: 5000,
        seed: 7,
        baseline: false,
        keyboard: None,
        table: false,
        unit_table: false,
        edit_one: true,
        edit_two: true,
        max_candidates: 0,
        counts: CountsCfg {
            split: Some(data.join("tests/data/speller_measure_fixture_types.txt")),
            held_out_pct: 50,
            tune_pct: 0,
            dir: Some(dir.clone()),
            weights: vec![
                weights_file(&dir, "w-0.toml", 0.0),
                weights_file(&dir, "w-big.toml", 0.4),
            ],
            counts_table: true,
            ..CountsCfg::default()
        },
    };
    let rows = measure(
        "fixture",
        &grammar,
        None,
        &cfg,
        uniform_pool,
        &[Stream::Uniform],
        None,
        "swh",
    );
    let with = |counts: bool, pop: &str| {
        rows.iter()
            .find(|r| r.counts.is_some() == counts && r.population == pop)
            .unwrap_or_else(|| panic!("row counts={counts} {pop}"))
    };
    // One run: the arm without counts, the counts arm with default weights and one per weights file, all with the table.
    for pop in ["unseen", "seen"] {
        let arms: Vec<_> = rows
            .iter()
            .filter(|r| r.population == pop && r.counts.is_some())
            .collect();
        assert_eq!(arms.len(), 3, "default plus two weights files ({pop})");
        assert!(
            arms.iter().all(|r| r.table.is_some()),
            "every counts arm sends the table"
        );
        assert!(
            arms.iter().all(|r| r.e1.n == arms[0].e1.n),
            "the same typos"
        );
    }
    for pop in ["unseen", "seen"] {
        assert_eq!(
            with(false, pop).e1.n,
            with(true, pop).e1.n,
            "both arms answer the same typos"
        );
    }
    assert!(
        with(true, "seen").e1.n + with(true, "unseen").e1.n > 0,
        "some held-out word made a typo"
    );
    let text = render(&rows, &cfg);
    assert!(text.contains("## Counts against none (#1389)"));
    assert!(text.contains("## Split behind the counts runs (#1389)"));
    assert!(text.contains("counts, default weights]"));
    assert!(text.contains("counts, weights w-big.toml]"));
    assert!(text.contains("## Weights verdicts (#1384)"));
    std::fs::remove_dir_all(&dir).ok();
}

/// A complete weights file with this `units_per_nat`.
fn weights_file(dir: &Path, name: &str, units_per_nat: f64) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    std::fs::write(
        &path,
        format!("format = \"pangloss-suggest-weights/v1\"\nlanguage = \"default\"\n[edit]\nsub = 1.0\nins = 1.0\ndel = 1.0\ntrans = 1.0\n[variant]\ncase = 0.0\ndiacritic = 0.0\nscript = 0.0\n[tier]\nedit1_offset = 0.0\nedit2_offset = 101.0\n[wordlist]\nvouched_cost_scale = 0.0\n[frequency]\nunits_per_nat = {units_per_nat}\n[keyboard]\nscale = 1.0\n"),
    )
    .unwrap();
    path
}

#[test]
fn every_weights_file_is_its_own_arm_after_the_default() {
    let v = counts_weight_variants(&[PathBuf::from("a.toml"), PathBuf::from("b.toml")]);
    assert_eq!(
        v,
        vec![
            None,
            Some(PathBuf::from("a.toml")),
            Some(PathBuf::from("b.toml"))
        ]
    );
    assert_eq!(counts_weight_variants(&[]), vec![None]);
}

#[test]
fn a_tuned_file_ships_only_with_a_report_gain_of_one_mdd() {
    // Gain 1.2 on MDD 1.1 with CI above 0 clears; 1.0 on MDD 1.1, CI touching 0, or no gain do not.
    assert_eq!(
        verdict(Part::Report, 1.2, 0.2, 1.1, 0.0, 0.5).1,
        "VERDICT SHIP"
    );
    assert_eq!(
        verdict(Part::Report, 1.2, 0.0, 1.1, 0.0, 0.5).1,
        "VERDICT HOLD"
    );
    assert_eq!(
        verdict(Part::Report, 1.0, 0.1, 1.1, 0.0, 0.5).1,
        "VERDICT HOLD"
    );
    assert_eq!(
        verdict(Part::Report, 0.0, 0.0, 0.0, 0.0, 0.5).1,
        "VERDICT HOLD"
    );
    // A top-5 loss of more than its MDD holds a top-1 gain back.
    assert_eq!(
        verdict(Part::Report, 3.0, 1.0, 1.1, -0.6, 0.5).1,
        "VERDICT HOLD"
    );
    // On the tune split a gain only names a candidate.
    assert_eq!(verdict(Part::Tune, 3.0, 1.0, 1.1, 0.0, 0.5).0, "tune");
    assert_ne!(
        verdict(Part::Tune, 3.0, 1.0, 1.1, 0.0, 0.5).1,
        "VERDICT SHIP"
    );
}

#[test]
fn sme_types_on_the_sami_layout_and_its_table_has_the_sami_letters() {
    assert_eq!(default_layout("sme"), "se");
    assert_eq!(default_layout("tam"), "tamil99");
    assert_eq!(default_layout("swh"), "qwerty");
    let mut cfg = Config::from_env();
    cfg.keyboard = None;
    let (table, source) = keyboard_table(&cfg, "sme").expect("sme has a table");
    assert_eq!(source, "cldr:se-t-k0-windows");
    // The base-layer letters touch their neighbours on the table and in the typist's adjacency, even as NFD units from `units()`.
    assert!(table["sub"]["š"].is_object());
    assert!(near("se", 'š').contains(&'á') && near("se", 'š').contains(&'a'));
    let nfd_sh = &units("š")[0];
    let nfd_a_acute = &units("á")[0];
    let pool: Vec<String> = se_pool(Some(nfd_sh), &[])
        .into_iter()
        .map(|(u, _)| u)
        .collect();
    assert!(pool.contains(nfd_a_acute), "NFD š slips to NFD á: {pool:?}");
    assert!(pool.iter().any(|u| u == "a"), "NFD š slips to a: {pool:?}");
    assert!(
        !pool.iter().any(|u| u.contains('\u{030C}')),
        "NFD š does not carry its caron onto neighbours: {pool:?}"
    );
    // Substituting on a Sami word with NFD accented units produces valid one-unit keyboard neighbours.
    let word = units("šáčž");
    let alphabet = units("aásešcčzž");
    for seed in 0..100u64 {
        let mut rng = Rng(seed);
        let t = one_edit(&mut rng, &word, &alphabet, se_pool);
        assert!(t.iter().all(|u| units(u).len() == 1), "seed {seed}: {t:?}");
    }
}

#[test]
fn weights_config_validation_and_malformed_toml_fail_fast() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = std::env::temp_dir().join(format!("speller-measure-wval-{}", std::process::id()));
    let a = weights_file(&dir.join("a"), "w.toml", 0.1);
    let b = weights_file(&dir.join("b"), "w.toml", 0.2);
    let bad = dir.join("bad.toml");
    std::fs::write(&bad, "not = [valid toml").unwrap();
    let invalid = |split: Option<PathBuf>, weights: Vec<PathBuf>| {
        let c = CountsCfg {
            split,
            weights,
            ..Default::default()
        };
        std::panic::catch_unwind(|| validate_counts_weights(&c)).is_err()
    };
    assert!(invalid(None, vec![a.clone()]));
    assert!(invalid(Some(a.clone()), vec![dir.join("nope.toml")]));
    assert!(invalid(Some(a.clone()), vec![a.clone(), b]));
    validate_counts_weights(&CountsCfg {
        split: Some(a.clone()),
        weights: vec![a],
        ..Default::default()
    });
    let mut cfg = Config::from_env();
    cfg.keyboard = None;
    cfg.counts = CountsCfg {
        counts_from: Some(data.join("tests/data/speller_measure_fixture_types.txt")),
        weights: vec![bad],
        ..Default::default()
    };
    let res = std::panic::catch_unwind(|| {
        measure(
            "f",
            &data.join("tests/data/speller_measure_fixture.xml"),
            None,
            &cfg,
            uniform_pool,
            &[Stream::Uniform],
            None,
            "swh",
        )
    });
    std::fs::remove_dir_all(&dir).ok();
    let msg = res
        .err()
        .and_then(|e| e.downcast_ref::<String>().cloned())
        .unwrap_or_default();
    assert!(msg.contains("weights probe failed"), "{msg}");
}

#[test]
fn weights_verdicts_refuses_ship_when_capped() {
    let row = |counts: &str, hit: bool, deadline: usize, work_cap: usize| GrammarRow {
        name: "g".into(),
        stream: Stream::Real,
        baseline: false,
        table: None,
        counts: Some(counts.into()),
        population: "seen".into(),
        accepted_corpus: 20,
        accepted_stem: 0,
        e2: Default::default(),
        load_start: "0".into(),
        load_end: "0".into(),
        e1: Tier {
            n: 20,
            per_typo: (1..=20).map(|i| (i, hit, hit, 1.0)).collect(),
            deadline,
            work_cap,
            ..Default::default()
        },
    };
    let ok = weights_verdicts(
        &[
            row(DEFAULT_WEIGHTS, false, 0, 0),
            row("weights w.toml", true, 0, 0),
        ],
        Part::Report,
    );
    assert!(ok.contains("| VERDICT SHIP |"), "{ok}");
    for (a_cap, b_dl) in [(0, 1), (1, 0)] {
        let out = weights_verdicts(
            &[
                row(DEFAULT_WEIGHTS, false, 0, a_cap),
                row("weights w.toml", true, b_dl, 0),
            ],
            Part::Report,
        );
        assert!(
            out.contains("| INCONCLUSIVE") && !out.contains("| VERDICT SHIP |"),
            "{out}"
        );
    }
}

#[test]
fn recorded_misspellings_are_counted_by_edit_tier() {
    let case = |o: &str, t: &str| Case {
        original: o.to_string(),
        recorded: Some((t.to_string(), "tag".to_string())),
    };
    let cases = [
        case("abcd", "abcd"),
        case("abcd", "abce"),
        case("abcd", "abdc"),
        case("abcd", "abxx"),
        case("abcd", "xyzw"),
    ];
    assert_eq!(edit_tiers(&cases), [2, 1, 1]);
}

#[test]
fn stream_names_parse() {
    assert_eq!(Stream::parse_list("all").len(), 6);
    assert_eq!(
        Stream::parse_list("uniform, real"),
        vec![Stream::Uniform, Stream::Real]
    );
}

#[test]
#[ignore = "lane measurement of local grammars; counts arm (#1389): SPELLER_MEASURE_SPLIT=<types file: word<TAB>count rows or a JSON object> deals every token to training or held out (SPELLER_MEASURE_SPLIT_SEED, SPELLER_MEASURE_HELD_OUT_PCT, SPELLER_MEASURE_TUNE_PCT, SPELLER_MEASURE_SPLIT_PART=report|tune), draws targets from held-out words only and adds an arm with the counts of the training part (built by the binary under test), SPELLER_MEASURE_COUNTS_FROM=<document> uses a ready document, SPELLER_MEASURE_WEIGHTS=<toml>[,<toml>...] each file is its own counts arm beside the counts arm with the default weights, all on the same typos, SPELLER_MEASURE_COUNTS_TABLE=1 makes the counts arms send the keyboard cost table too (#1384); streams: SPELLER_MEASURE_STREAMS=uniform,own-pairs,phonetic,mixed,real,keyboard (keyboard layout: SPELLER_MEASURE_KEYBOARD=qwerty|azerty|tamil99|se, default se for an sme grammar; real fetches the typo list by rust/tools/fetch-sme-typos.ps1, or reads SPELLER_MEASURE_REAL_TYPOS; it skips with a message when neither works); SPELLER_MEASURE_BASELINE=1 also runs every stream with phonetic: false; SPELLER_MEASURE_TABLE=1 also asks every typo with the keyboard cost table of the stream's layout (not for tamil99), request by request beside the run without; SPELLER_MEASURE_NO_DEADLINE=1 sets the 10 s request timeout (the most the engine allows); real runs only on a grammar whose language tag is sme, as name or name@lang; runner: SPELLER_MEASURE=tam=<fwdata>,swh=<fwdata>,sme=<fwdata>:<words.tsv> rust/tools/pg.ps1 -Mode test -Package pg-cli -Filter speller_measure_rig --features pg-cli/foma-tools -- --ignored"]
fn speller_measure_rig() {
    let spec = std::env::var("SPELLER_MEASURE").expect("SPELLER_MEASURE=name=path[:words.tsv],...");
    let cfg = Config::from_env();
    validate_counts_weights(&cfg.counts);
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
