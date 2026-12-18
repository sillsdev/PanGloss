use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

use super::typos::{osa, units};
use super::{Case, BIN};

/// Default share of 1-edit targets in mixed-tier mode (85.2% E1 / 14.8% E2, from `sme` recorded misspellings: 494 E1, 86 E2; #1384).
pub(super) const DEFAULT_MIXED_E1_PCT: f64 = 85.2;
/// Default `maxCandidates` bound when `SPELLER_MEASURE_MIXED=1` and `SPELLER_MEASURE_MAX_CANDIDATES` is unset (#1384).
pub(super) const DEFAULT_MIXED_MAX_CANDIDATES: u64 = 20_000;

pub(super) struct Config {
    pub(super) accepted_words: usize,
    pub(super) min_len: usize,
    pub(super) max_len: usize,
    pub(super) timeout_ms: u64,
    pub(super) seed: u64,
    /// Also run every stream with `phonetic: false` (the baseline without the phonetic tiers).
    pub(super) baseline: bool,
    /// The layout the `keyboard` stream types on: `qwerty`, `azerty` or `tamil99`; by default `tamil99` for a `tam` grammar and `qwerty` for any other.
    pub(super) keyboard: Option<String>,
    /// Also run every stream with the keyboard `costTable` of the layout the `keyboard` stream types on, interleaved request by request with the arm without it (#1052 slice 1).
    pub(super) table: bool,
    /// Also run a table that costs every edit 1.0 (`SPELLER_MEASURE_UNIT_TABLE`): the costed search with nothing cheaper than the default, which separates the costed path's own price from the price of 0.5-cost neighbours.
    pub(super) unit_table: bool,
    /// Whether to measure one-edit typos (`SPELLER_MEASURE_E1`, default on); off, the E1 rows are empty.
    pub(super) edit_one: bool,
    /// Whether to measure two-edit typos (`SPELLER_MEASURE_E2`, default on); off, the E2 rows are empty.
    pub(super) edit_two: bool,
    /// Whether to measure mixed 1- and 2-edit typos at `maxEdits=2` (`SPELLER_MEASURE_MIXED`, default off; #1384).
    pub(super) mixed: bool,
    /// Share of 1-edit targets in mixed mode (`SPELLER_MEASURE_MIXED_E1_PCT`, default 85.2).
    pub(super) mixed_e1_pct: f64,
    /// `maxCandidates` on every request (`SPELLER_MEASURE_MAX_CANDIDATES`, 0 = none): a work bound that does not depend on the clock.
    pub(super) max_candidates: u64,
    /// The counts arm and the split its words come from (#1389).
    pub(super) counts: CountsCfg,
}

impl Config {
    pub(super) fn from_env() -> Config {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    pub(super) fn from_lookup<F>(get: F) -> Config
    where
        F: Fn(&str) -> Option<String>,
    {
        let var = |k: &str| get(k).filter(|v| !v.trim().is_empty());
        let num = |k: &str, d: u64| var(k).and_then(|v| v.trim().parse().ok()).unwrap_or(d);
        let mixed = num("SPELLER_MEASURE_MIXED", 0) != 0;
        let mixed_e1_pct = match var("SPELLER_MEASURE_MIXED_E1_PCT") {
            Some(v) => v.trim().parse::<f64>().unwrap_or_else(|e| {
                panic!("SPELLER_MEASURE_MIXED_E1_PCT is not a number ({v:?}): {e}")
            }),
            None => DEFAULT_MIXED_E1_PCT,
        };
        validate_mixed_e1_pct(mixed_e1_pct);
        let max_candidates = match var("SPELLER_MEASURE_MAX_CANDIDATES") {
            Some(v) => v.trim().parse::<u64>().unwrap_or_else(|e| {
                panic!("SPELLER_MEASURE_MAX_CANDIDATES is not an integer ({v:?}): {e}")
            }),
            None if mixed => {
                println!(
                    "warning: SPELLER_MEASURE_MAX_CANDIDATES unset in mixed mode; defaulting to {DEFAULT_MIXED_MAX_CANDIDATES}"
                );
                DEFAULT_MIXED_MAX_CANDIDATES
            }
            None => 0,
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
            keyboard: var("SPELLER_MEASURE_KEYBOARD"),
            table: num("SPELLER_MEASURE_TABLE", 0) != 0,
            unit_table: num("SPELLER_MEASURE_UNIT_TABLE", 0) != 0,
            edit_one: num("SPELLER_MEASURE_E1", 1) != 0,
            edit_two: num("SPELLER_MEASURE_E2", 1) != 0,
            mixed,
            mixed_e1_pct,
            max_candidates,
            counts: CountsCfg::from_lookup(&get),
        }
    }
}

/// Which part of the held-out words the typo targets are drawn from. The two parts never share a word, so a weight sweep tunes on `Tune` and the final report is read on `Report`.
#[derive(Copy, Clone, PartialEq, Eq, Debug, Default)]
pub(super) enum Part {
    Tune,
    #[default]
    Report,
}

/// The label of the counts arm that keeps the default weights.
pub(super) const DEFAULT_WEIGHTS: &str = "default weights";

/// The weights each counts arm sends: the default (no file), then every named file in order. Several files in one run are scored on the same typos (#1384).
pub(super) fn counts_weight_variants(files: &[PathBuf]) -> Vec<Option<PathBuf>> {
    std::iter::once(None)
        .chain(files.iter().cloned().map(Some))
        .collect()
}

/// Rejects an out-of-range mixed 1-edit percentage before sampling starts (#1384).
pub(super) fn validate_mixed_e1_pct(pct: f64) {
    assert!(
        pct.is_finite() && pct > 0.0 && pct < 100.0,
        "SPELLER_MEASURE_MIXED_E1_PCT must be strictly between 0 and 100, got {pct}"
    );
}

/// Deterministic 1-edit (`1`) vs 2-edit (`2`) assignment from `rng` at probability `e1_pct / 100` (#1384).
pub(super) fn choose_mixed_edits(rng: &mut Rng, e1_pct: f64) -> u64 {
    validate_mixed_e1_pct(e1_pct);
    let unit = (rng.next() >> 11) as f64 / ((1u64 << 53) as f64);
    if unit * 100.0 < e1_pct {
        1
    } else {
        2
    }
}

/// Checks `SPELLER_MEASURE_WEIGHTS` and `SPELLER_MEASURE_DOC_JSONL` before any split, sampling, or counts build: requires counts or doc JSONL, existing files, and unique basenames (#1384, #1339).
pub(super) fn validate_counts_weights(cfg: &CountsCfg) {
    cfg.doc_jsonl.validate();
    if cfg.weights.is_empty() {
        return;
    }
    assert!(
        cfg.split.is_some() || cfg.counts_from.is_some() || cfg.doc_jsonl.is_configured(),
        "SPELLER_MEASURE_WEIGHTS requires SPELLER_MEASURE_SPLIT, SPELLER_MEASURE_COUNTS_FROM, or SPELLER_MEASURE_DOC_JSONL"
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

/// Opt-in per-document evaluation JSONL (`SPELLER_MEASURE_DOC_JSONL`): either one path for all grammars or `<lang>=<path>,...` (#1339).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum DocJsonl {
    #[default]
    None,
    Single(PathBuf),
    ByLang(BTreeMap<String, PathBuf>),
}

impl DocJsonl {
    pub(super) fn from_str_val(v: &str) -> Self {
        let trimmed = v.trim();
        if trimmed.is_empty() {
            return Self::None;
        }
        if !trimmed.contains('=') {
            return Self::Single(PathBuf::from(trimmed));
        }
        let mut map = BTreeMap::new();
        for item in trimmed.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let (lang, path) = item.split_once('=').unwrap_or_else(|| {
                panic!("SPELLER_MEASURE_DOC_JSONL entry must be <lang>=<path>, got {item:?}")
            });
            let (lang, path) = (lang.trim(), path.trim());
            assert!(
                !lang.is_empty(),
                "SPELLER_MEASURE_DOC_JSONL has empty language key in {item:?}"
            );
            assert!(
                !path.is_empty(),
                "SPELLER_MEASURE_DOC_JSONL has empty path for {lang:?}"
            );
            assert!(
                map.insert(lang.to_string(), PathBuf::from(path)).is_none(),
                "duplicate language {lang:?} in SPELLER_MEASURE_DOC_JSONL"
            );
        }
        assert!(
            !map.is_empty(),
            "SPELLER_MEASURE_DOC_JSONL must not be empty"
        );
        Self::ByLang(map)
    }

    pub(super) fn is_configured(&self) -> bool {
        !matches!(self, Self::None)
    }

    pub(super) fn path_for(&self, name: &str, lang: &str) -> Option<&Path> {
        match self {
            Self::None => None,
            Self::Single(p) => Some(p.as_path()),
            Self::ByLang(m) => m.get(name).or_else(|| m.get(lang)).map(PathBuf::as_path),
        }
    }

    pub(super) fn validate(&self) {
        match self {
            Self::None => {}
            Self::Single(p) => {
                assert!(
                    p.is_file(),
                    "SPELLER_MEASURE_DOC_JSONL file does not exist: {}",
                    p.display()
                );
            }
            Self::ByLang(m) => {
                for (lang, p) in m {
                    assert!(
                        p.is_file(),
                        "SPELLER_MEASURE_DOC_JSONL file for {lang:?} does not exist: {}",
                        p.display()
                    );
                }
            }
        }
    }
}

/// The counts arm (#1389): the same requests with and without a morpheme-stats document, and with a given weights file. The document is whatever the binary under test writes and reads, so the harness does not depend on its version.
#[derive(Clone, Debug)]
pub(super) struct CountsCfg {
    /// Word types with token counts (`word<TAB>count` rows, or a JSON object of word to count) that are split into a training part and held-out words.
    pub(super) split: Option<PathBuf>,
    /// Seed of the split; recorded in the report.
    pub(super) split_seed: u64,
    /// Percent of every word's tokens held out of training.
    pub(super) held_out_pct: u64,
    /// Percent of the held-out word types that belong to the tuning part.
    pub(super) tune_pct: u64,
    /// The part the targets are drawn from.
    pub(super) part: Part,
    /// A ready counts document, used instead of building one from the training part.
    pub(super) counts_from: Option<PathBuf>,
    /// `pangloss-suggest-weights/v1` files (`SPELLER_MEASURE_WEIGHTS`, comma separated). Each one is its own counts arm, all scored on the same typos, next to the counts arm that keeps the default weights, so a grid of weights costs one typo generation (#1384).
    pub(super) weights: Vec<PathBuf>,
    /// The counts arms also send the keyboard `costTable` (`SPELLER_MEASURE_COUNTS_TABLE`, #1384): the weight `units_per_nat` is invisible without a table, which gives edits different prices.
    pub(super) counts_table: bool,
    /// Where the training text and counts document are written; the run's output directory when absent.
    pub(super) dir: Option<PathBuf>,
    /// Per-document evaluation JSONL (`SPELLER_MEASURE_DOC_JSONL`, #1339).
    pub(super) doc_jsonl: DocJsonl,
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
            doc_jsonl: DocJsonl::None,
        }
    }
}

impl CountsCfg {
    pub(super) fn from_lookup<F>(get: &F) -> CountsCfg
    where
        F: Fn(&str) -> Option<String>,
    {
        let var = |k: &str| get(k).filter(|v| !v.is_empty());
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
            doc_jsonl: var("SPELLER_MEASURE_DOC_JSONL")
                .map(|v| DocJsonl::from_str_val(&v))
                .unwrap_or(DocJsonl::None),
        }
    }
}

/// Word types and token counts from `word<TAB>count` rows (a header or a row without a count is skipped) or a JSON object of word to count, in NFC, counts of equal words added, sorted by word.
pub(super) fn read_types(path: &Path) -> Vec<(String, u64)> {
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
pub(super) struct Split {
    /// Training tokens per word type, for the counts document.
    pub(super) train: Vec<(String, u64)>,
    pub(super) unseen: Vec<String>,
    pub(super) seen: Vec<String>,
    /// Held-out word types over both parts, and tokens held out.
    pub(super) held_types: usize,
    pub(super) held_tokens: u64,
    /// Word types of the tuning part and of the report part.
    pub(super) tune_types: usize,
    pub(super) report_types: usize,
}

/// Each token of a type goes to the held-out side with probability `held_out_pct`, drawn from the word and the seed alone, so the split repeats and does not depend on file order. A type with a held-out token is a held-out word; it is `seen` when it also has a training token. Held-out types are then dealt to the tuning part (`tune_pct` percent, by a second hash) or the report part, and only `part`'s words become targets.
pub(super) fn split_types(types: &[(String, u64)], cfg: &CountsCfg) -> Split {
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
pub(super) fn build_counts_doc(
    project: &Path,
    train: &[(String, u64)],
    dir: &Path,
    name: &str,
) -> PathBuf {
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
pub(super) fn edit_shares_info() -> &'static std::sync::Mutex<Vec<String>> {
    static INFO: OnceLock<std::sync::Mutex<Vec<String>>> = OnceLock::new();
    INFO.get_or_init(Default::default)
}

/// The counts of one, two and three-or-more-edit recorded misspellings.
pub(super) fn edit_tiers(cases: &[Case]) -> [usize; 3] {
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
pub(super) fn counts_info() -> &'static std::sync::Mutex<Vec<String>> {
    static INFO: OnceLock<std::sync::Mutex<Vec<String>>> = OnceLock::new();
    INFO.get_or_init(Default::default)
}

/// Seeded splitmix64, so a run repeats.
pub(super) struct Rng(pub(super) u64);
impl Rng {
    pub(super) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub(super) fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}
