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
    /// Training counts for `suggest` (#1341): a JSON object of word to count, or a TSV of word and count. The same `serve` answers every typo twice, once holding counts built from it and once holding none.
    counts_from: Option<PathBuf>,
    /// With counts, only words whose hash falls in one of this many buckets are typo targets, and they are left out of the counting: held-out words. 0 holds nothing out.
    holdout: u64,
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
            // No-deadline mode asks for the longest timeout the engine allows (10 s), so a deadline stop is rare; the deadline column says how rare.
            timeout_ms: if num("SPELLER_MEASURE_NO_DEADLINE", 0) != 0 {
                10_000
            } else {
                num("SPELLER_MEASURE_TIMEOUT_MS", 10_000)
            },
            seed: num("SPELLER_MEASURE_SEED", 1059),
            baseline: num("SPELLER_MEASURE_BASELINE", 0) != 0,
            keyboard: std::env::var("SPELLER_MEASURE_KEYBOARD").ok(),
            table: num("SPELLER_MEASURE_TABLE", 0) != 0,
            counts_from: std::env::var("SPELLER_MEASURE_COUNTS_FROM")
                .ok()
                .map(PathBuf::from),
            holdout: num("SPELLER_MEASURE_HOLDOUT", 5),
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

/// The units a slip from `from` reaches on `layout`: each neighbour of its base key, carrying the marks of `from` (a mark is typed after the base, so a slip of the base keeps it). Only the base key slips; a slip of a vowel sign on its own key is not modelled.
fn adjacent_pool(layout: &str, from: Option<&str>) -> Vec<(String, u32)> {
    let Some(from) = from else { return Vec::new() };
    let mut chars = from.chars();
    let Some(base) = chars.next() else {
        return Vec::new();
    };
    let marks: String = chars.collect();
    let base = base.to_lowercase().next().unwrap_or(base);
    adjacency()[layout]
        .get(&base)
        .map(|near| near.iter().map(|n| (format!("{n}{marks}"), 1)).collect())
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

/// The pool the `keyboard` stream uses: the named layout, else Tamil99 for a `tam` grammar and QWERTY for any other.
fn keyboard_pool(cfg: &Config, lang: &str) -> SubstitutionPool {
    match cfg
        .keyboard
        .as_deref()
        .unwrap_or(if lang == "tam" { "tamil99" } else { "qwerty" })
    {
        "qwerty" => qwerty_pool,
        "azerty" => azerty_pool,
        "tamil99" => tamil99_pool,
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

/// FNV-1a over the NFC bytes: which held-out bucket a word is in, the same on every run.
fn held_out(word: &str, cfg: &Config) -> bool {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in word.nfc().collect::<String>().bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    cfg.holdout > 0 && h.is_multiple_of(cfg.holdout)
}

/// Whether `word` may be a typo target: with counts and a hold-out, only a held-out word.
fn is_target(word: &str, cfg: &Config) -> bool {
    cfg.counts_from.is_none() || cfg.holdout == 0 || held_out(word, cfg)
}

/// The words and counts of the counts source, held-out words dropped, scaled down (each count rounded up) to at most five million tokens.
fn training_words(cfg: &Config) -> Vec<(String, u64)> {
    let path = cfg.counts_from.as_ref().expect("counts source");
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read counts source: {e}"));
    let mut words: Vec<(String, u64)> = if path.extension().is_some_and(|e| e == "json") {
        let map: serde_json::Map<String, Value> =
            serde_json::from_str(&text).expect("a JSON object of word to count");
        map.into_iter()
            .filter_map(|(w, n)| n.as_u64().map(|n| (w, n)))
            .collect()
    } else {
        text.lines()
            .filter_map(|l| {
                let (w, n) = l.split_once('\t')?;
                Some((w.to_string(), n.trim().parse().ok()?))
            })
            .collect()
    };
    words.retain(|(w, _)| !held_out(w, cfg));
    let total: u64 = words.iter().map(|(_, n)| n).sum();
    let factor = total.div_ceil(5_000_000).max(1);
    for (_, n) in &mut words {
        *n = n.div_ceil(factor);
    }
    println!(
        "counts source: {} types after hold-out, {} tokens, scaled by 1/{factor}",
        words.len(),
        total
    );
    words.sort();
    words
}

/// Counts the training words with `pangloss morpheme-stats` and returns the document's path.
fn build_counts(project: &Path, cfg: &Config) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("speller-measure-counts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let text = dir.join("training.txt");
    let mut out = std::io::BufWriter::new(std::fs::File::create(&text).unwrap());
    for (word, n) in training_words(cfg) {
        let mut left = n;
        while left > 0 {
            let each = left.min(40);
            writeln!(out, "{}", vec![word.as_str(); each as usize].join(" ")).unwrap();
            left -= each;
        }
    }
    drop(out);
    let stats = dir.join("stats.json");
    let bin = std::env::var("SPELLER_MEASURE_BIN").unwrap_or_else(|_| BIN.to_string());
    let status = Command::new(bin)
        .arg("morpheme-stats")
        .arg(project)
        .arg(&text)
        .arg("--out")
        .arg(&stats)
        .args(["--threads", "4"])
        .status()
        .expect("run pangloss morpheme-stats");
    assert!(status.success(), "morpheme-stats failed");
    std::fs::remove_file(&text).ok();
    stats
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

#[derive(Default)]
struct Tier {
    n: usize,
    top1: usize,
    top5: usize,
    /// Sum of the 1-based rank of the target over the requests that returned it, and how many did.
    rank_sum: usize,
    ranked: usize,
    latencies_ms: Vec<f64>,
    /// The latencies of the requests this arm was asked first on a typo: the session's verdict cache is cold for them, where an arm asked second finds the candidates the first just checked.
    first_ms: Vec<f64>,
    deadline: usize,
    more_behind: usize,
    skipped: usize,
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
    /// True for the run on the session that holds training counts (#1341).
    counts: bool,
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
    /// Asked of the session that holds training counts.
    counts: bool,
}

/// Counts one answer into the tier of its arm.
fn record(tier: &mut Tier, a: &Value, ms: f64, original: &str, tag: Option<&str>) {
    let Some(group) = a["results"].get(0) else {
        tier.skipped += 1;
        return;
    };
    tier.n += 1;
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
    cases: &[Case],
    stream: Stream,
    typist: &Typist,
    edits: u64,
    arms: &[Arm],
    cfg: &Config,
    rng: &mut Rng,
    alphabet: &[String],
    pool: SubstitutionPool,
    counted: Option<&Path>,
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
        let mut order: Vec<usize> = (0..arms.len()).collect();
        order.rotate_left(asked % arms.len());
        for (place, i) in order.into_iter().enumerate() {
            let (arm, tier) = (&arms[i], &mut tiers[i]);
            let mut req = json!({"op":"suggest","word":typo,"maxEdits":edits,"timeoutMs":cfg.timeout_ms,"maxSuggestions":MAX_SUGGESTIONS});
            if arm.baseline {
                req["phonetic"] = json!(false);
            }
            if let Some((table, _)) = &arm.table {
                req["costTable"] = table.clone();
            }
            let held = counted.filter(|_| arm.counts);
            if let Some(stats) = held {
                let a = serve.ask(json!({"op":"morphemeStats","path":stats.to_string_lossy()}));
                assert!(a["loaded"] == true, "morphemeStats refused: {a}");
            }
            // The clock runs on the request alone: loading and clearing the counts is not timed.
            let started = Instant::now();
            let a = serve.ask(req);
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            if held.is_some() {
                serve.ask(json!({"op":"morphemeStats","clear":true}));
            }
            record(tier, &a, ms, original, tag.as_deref());
            if place == 0 {
                tier.first_ms.push(ms);
            }
        }
    }
    for tier in &mut tiers {
        tier.latencies_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
        tier.first_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    }
    tiers
}

/// The keyboard cost table for the layout the `keyboard` stream types on, built by `pg-keyboard`, and its `source`. `None` for Tamil99: no Tamil99 table exists yet, so a `tam` grammar has no table arm (the stream's typist is independent of the builder either way).
fn keyboard_table(cfg: &Config, lang: &str) -> Option<(Value, String)> {
    let layout =
        match cfg
            .keyboard
            .as_deref()
            .unwrap_or(if lang == "tam" { "tamil99" } else { "qwerty" })
        {
            "qwerty" => "en-windows",
            "azerty" => "fr-windows",
            _ => return None,
        };
    let table =
        pg_keyboard::build_cost_table(&pg_keyboard::layout(layout).expect("embedded layout"));
    let source = table.source.clone();
    Some((serde_json::to_value(table).unwrap(), source))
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
            .filter(|w| (cfg.min_len..=cfg.max_len).contains(&units(w).len()) && is_word_text(w))
            .filter(|w| is_target(w, cfg))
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
    let generated: Vec<Case> = originals
        .iter()
        .map(|o| Case {
            original: o.clone(),
            recorded: None,
        })
        .collect();
    let recorded: Vec<Case> = match (streams.contains(&Stream::Real), real) {
        (true, Some(list)) => {
            let mut seen_pairs = HashSet::new();
            let mut pairs: Vec<&RealTypo> = list
                .iter()
                .filter(|r| (cfg.min_len..=cfg.max_len).contains(&units(&r.correct).len()))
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
    let mut arms = vec![Arm {
        baseline: false,
        table: None,
        counts: false,
    }];
    if baseline_ok {
        arms.push(Arm {
            baseline: true,
            table: None,
            counts: false,
        });
    }
    if cfg.table {
        match keyboard_table(cfg, lang) {
            Some(table) => arms.push(Arm {
                baseline: false,
                table: Some(table),
                counts: false,
            }),
            None => println!(
                "{name}: no table arm, there is no table for this keyboard (Tamil99 has none yet)"
            ),
        }
    }
    // One session answers both arms: the counts arm loads the document before its request and clears it after, so the arms differ in nothing else.
    let counted = cfg.counts_from.as_ref().map(|_| {
        let stats = build_counts(project, cfg);
        let a = serve.ask(json!({"op":"morphemeStats","path":stats.to_string_lossy()}));
        println!(
            "{name}: counts loaded, {} morphemes, {} groups, {} parsed tokens",
            a["morphemes"], a["groups"], a["parsedTokens"]
        );
        assert!(a["loaded"] == true, "morphemeStats refused: {a}");
        serve.ask(json!({"op":"morphemeStats","clear":true}));
        stats
    });
    if counted.is_some() {
        arms.push(Arm {
            baseline: false,
            table: None,
            counts: true,
        });
    }
    let mut rows = Vec::new();
    for (index, &stream) in streams.iter().enumerate() {
        // Reseeded per stream so a stream's typos do not depend on which streams ran before it; every arm asks the same typos.
        rng = Rng(cfg.seed ^ (index as u64 + 1).wrapping_mul(0x9E37_79B9));
        let cases = if stream == Stream::Real {
            &recorded
        } else {
            &generated
        };
        let e1s = run_tier(
            &mut serve,
            cases,
            stream,
            &typist,
            1,
            &arms,
            cfg,
            &mut rng,
            &alphabet,
            pool,
            counted.as_deref(),
        );
        let e2s = run_tier(
            &mut serve,
            cases,
            stream,
            &typist,
            2,
            &arms,
            cfg,
            &mut rng,
            &alphabet,
            pool,
            counted.as_deref(),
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
                counts: arm.counts,
                accepted_corpus: accepted.iter().filter(|(_, c)| *c).count(),
                accepted_stem: accepted.iter().filter(|(_, c)| !*c).count(),
                e1,
                e2,
                load_start: load_start.clone(),
                load_end: load_one_minute(),
            });
        }
    }
    if let Some(stats) = &counted {
        std::fs::remove_file(stats).ok();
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
    if r.counts {
        return " [counts]".to_string();
    }
    match (&r.table, r.baseline) {
        (Some(source), _) => format!(" [table {source}]"),
        (None, true) => " [phonetic: false]".to_string(),
        (None, false) => String::new(),
    }
}

/// For each run with a table, its numbers beside the same grammar, stream and edits without one: top-1, top-5, p50 and the deadline rate of both arms, which the arms measured request by request.
fn table_comparison(rows: &[GrammarRow]) -> String {
    let mut out = String::new();
    for with in rows.iter().filter(|r| r.table.is_some() && !r.counts) {
        let Some(without) = rows.iter().find(|r| {
            r.name == with.name
                && r.stream == with.stream
                && r.table.is_none()
                && !r.baseline
                && !r.counts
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
    format!(
        "\n## Keyboard cost table against none\n\nEach typo was asked twice back to back, in alternating order, once without a `costTable` and once with the table of the layout the `keyboard` stream types on (QWERTY: en-windows; AZERTY: fr-windows; no table for Tamil99). Judge a row only when both deadline rates are about 0%: a search the deadline cut short loses candidates in a load-dependent way.\n\n| grammar | stream | edits | typos | top-1 without | top-1 with | top-5 without | top-5 with | p50 ms without | p50 ms with | p50 change | deadline without | deadline with |\n|---|---|---|---|---|---|---|---|---|---|---|---|---|\n{out}"
    )
}

/// For each run on the counts session (#1341), its numbers beside the same grammar, stream and edits without one: top-1, top-5, p50 and the deadline rate of both arms, which the arms measured request by request.
fn counts_comparison(rows: &[GrammarRow]) -> String {
    let mut out = String::new();
    for with in rows.iter().filter(|r| r.counts) {
        let Some(without) = rows.iter().find(|r| {
            r.name == with.name
                && r.stream == with.stream
                && r.table.is_none()
                && !r.baseline
                && !r.counts
        }) else {
            continue;
        };
        for (label, a, b) in [("1", &without.e1, &with.e1), ("2", &without.e2, &with.e2)] {
            let p50 = |t: &Tier| percentile(&t.first_ms, 0.5);
            let (p50a, p50b) = (p50(a), p50(b));
            out += &format!(
                "| {} | {} | {} | {} | {} | {} | {} | {} | {:.1} | {:.1} | {:+.1}% | {} | {} |\n",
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
    format!(
        "\n## Training counts against none\n\nEach typo was asked twice, in alternating order, of a session holding no counts and of one holding `morphemeStats` built from the language's own text, with the held-out words (the typo targets) left out of the counting. Both arms ask one session, so the second arm of a typo finds its candidates in the session's verdict cache; the p50 columns count only the requests each arm was asked first, which are cold. Judge a row only when both deadline rates are about 0%.\n\n| grammar | stream | edits | typos | top-1 without | top-1 with | top-5 without | top-5 with | p50 ms first without | p50 ms first with | p50 change | deadline without | deadline with |\n|---|---|---|---|---|---|---|---|---|---|---|---|---|\n{out}"
    )
}

fn render(rows: &[GrammarRow], cfg: &Config) -> String {
    let cores = std::thread::available_parallelism().map_or(0, |n| n.get());
    let mut out = format!(
        "# Speller measurement (#1059)\n\nCounts and timings only; no word forms. Measured on the PanGloss main commit `{}` (this branch's merge base). Grammars are measured one at a time against `pangloss serve` defaults, on a {cores}-core host that was not idle: the `load` column is the 1-minute load average when that grammar started and finished, and absolute ms are inflated by it. Seed {}, request timeout {} ms, at most {MAX_SUGGESTIONS} suggestions, one warm-up request per grammar so the screen is built, uniform typo weights except the `keyboard` stream. An edit is one unit, a base letter with its marks (a Tamil consonant with its pulli is one unit), and the distance is counted over units (#1351). `mean rank` is the mean 1-based rank of the target over the requests that returned it.\n\n- Streams: `keyboard` slips a key for a neighbour on a hand-written QWERTY, AZERTY or Tamil99 adjacency fixture (Tamil99 for a `tam` grammar, else QWERTY, or `SPELLER_MEASURE_KEYBOARD`), written independently of any cost-table builder (Tamil99 slips cover consonants, vowels, the vowel signs ா ி ீ ு ூ ெ ே ை and the length mark ௗ, which with them also stand for the two-part vowels ொ ோ ௌ, each an NFD pair of units); `uniform` is the control; `own-pairs` swaps by the grammar's own phonetic pairs (a coverage ceiling); `phonetic` swaps by a test-only table of sound neighbours whose digraph and doubled-vowel rows (sh, ch, ph, th, kh, ng, aa, ee, oo) overlap the grammar's multigraph and geminate pair sources and whose sources are: {SOUND_NEIGHBOUR_SOURCES}; `mixed` is a phonetic swap, half the time plus a uniform edit; `real` replays recorded North Sami misspellings and runs only on a grammar tagged `sme`. A multigraph swap is two character edits, so at edits 1 the `phonetic`, `own-pairs` and `mixed` rows hold only single-character swaps. `no swap` counts words the stream had no applicable change for (no typo made); it is the part of the sample that did not shrink silently.\n- `deadline`: the search stopped on the request timeout. `more behind`: it stopped incomplete for another reason, in practice a full suggestion list with more candidates behind it. A search that neither stopped is complete.\n- `screen rejection` is screened-out over candidates reached before the search stopped, including case and diacritic candidates; on a search the deadline cut short it describes the cheap prefix of the candidate order.\n- `budget p50` compares the p50 with the #919 budget (E1 0.3 s, E2 1 s); with the timeout above the budget, a deadline-bound search is distinguishable from a slow one.\n\n",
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
    if r.stream != Stream::Uniform {
        return true;
    }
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
        baseline: true,
        keyboard: None,
        table: true,
        counts_from: None,
        holdout: 0,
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
    assert!(screen_works(row), "the screen backs every E1 answer");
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
        counts_from: None,
        holdout: 0,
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
        counts_from: None,
        holdout: 0,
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
    for layout in ["qwerty", "azerty", "tamil99"] {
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
            counts_from: None,
            holdout: 0,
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

#[test]
fn stream_names_parse() {
    assert_eq!(Stream::parse_list("all").len(), 6);
    assert_eq!(
        Stream::parse_list("uniform, real"),
        vec![Stream::Uniform, Stream::Real]
    );
}

#[test]
#[ignore = "lane measurement of local grammars; streams: SPELLER_MEASURE_STREAMS=uniform,own-pairs,phonetic,mixed,real,keyboard (keyboard layout: SPELLER_MEASURE_KEYBOARD=qwerty|azerty|tamil99; real fetches the typo list by rust/tools/fetch-sme-typos.ps1, or reads SPELLER_MEASURE_REAL_TYPOS; it skips with a message when neither works); SPELLER_MEASURE_BASELINE=1 also runs every stream with phonetic: false; SPELLER_MEASURE_TABLE=1 also asks every typo with the keyboard cost table of the stream's layout (not for tamil99), request by request beside the run without; SPELLER_MEASURE_COUNTS_FROM=<json or tsv of word and count> also asks every typo of a second session holding counts built from it, with SPELLER_MEASURE_HOLDOUT (default 5) buckets held out; SPELLER_MEASURE_NO_DEADLINE=1 sets the 10 s request timeout (the most the engine allows); real runs only on a grammar whose language tag is sme, as name or name@lang; runner: SPELLER_MEASURE=tam=<fwdata>,swh=<fwdata>,sme=<fwdata>:<words.tsv> rust/tools/pg.ps1 -Mode test -Package pg-cli -Filter speller_measure_rig --features pg-cli/foma-tools -- --ignored"]
fn speller_measure_rig() {
    let spec = std::env::var("SPELLER_MEASURE").expect("SPELLER_MEASURE=name=path[:words.tsv],...");
    let cfg = Config::from_env();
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
        assert!(screen_works(r), "the screen does not work on {}", r.name);
    }
}
