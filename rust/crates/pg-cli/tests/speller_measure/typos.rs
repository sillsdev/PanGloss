use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

use unicode_normalization::char::canonical_combining_class;
use unicode_normalization::UnicodeNormalization;

use super::config::{Config, Rng};

/// A letter as the typist sees it: a base character with its combining marks, in NFD (the same unit definition as `candidates::units` in pg-service, kept here so the measurement does not depend on the code under test). A Tamil consonant with its pulli is one unit.
pub(super) fn is_mark(c: char) -> bool {
    canonical_combining_class(c) != 0
        || matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/// The units of a word, which is turned to NFD first.
pub(super) fn units(word: &str) -> Vec<String> {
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
pub(super) fn is_word_text(w: &str) -> bool {
    w.chars().all(|c| c.is_alphabetic() || is_mark(c))
}

/// Hook for keyboard-weighted typos (#1058): the units a substitution may use for `from`, with weights. For an insertion `from` is the unit next to the place, so a keyboard pool can slip from a neighbouring key. An empty answer means the pool knows no neighbour, and the typo falls back to uniform. The default is uniform over the grammar's own alphabet.
pub(super) type SubstitutionPool =
    fn(from: Option<&str>, alphabet: &[String]) -> Vec<(String, u32)>;

pub(super) fn uniform_pool(_from: Option<&str>, alphabet: &[String]) -> Vec<(String, u32)> {
    alphabet.iter().map(|c| (c.clone(), 1)).collect()
}

/// Key adjacency written by hand in `tests/data/keyboard_adjacency.tsv`: layout, key, neighbours. Nothing in it comes from a cost-table builder.
pub(super) fn adjacency() -> &'static HashMap<String, HashMap<char, Vec<char>>> {
    static TABLE: OnceLock<HashMap<String, HashMap<char, Vec<char>>>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut out: HashMap<String, HashMap<char, Vec<char>>> = HashMap::new();
        for line in include_str!("../data/keyboard_adjacency.tsv").lines() {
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
pub(super) fn adjacent_pool(layout: &str, from: Option<&str>) -> Vec<(String, u32)> {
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

pub(super) fn qwerty_pool(from: Option<&str>, _alphabet: &[String]) -> Vec<(String, u32)> {
    adjacent_pool("qwerty", from)
}

fn azerty_pool(from: Option<&str>, _alphabet: &[String]) -> Vec<(String, u32)> {
    adjacent_pool("azerty", from)
}

fn tamil99_pool(from: Option<&str>, _alphabet: &[String]) -> Vec<(String, u32)> {
    adjacent_pool("tamil99", from)
}

pub(super) fn se_pool(from: Option<&str>, _alphabet: &[String]) -> Vec<(String, u32)> {
    adjacent_pool("se", from)
}

/// The layout a language types on when `SPELLER_MEASURE_KEYBOARD` names none: Tamil99 for `tam`, Northern Sami (`se`, #1384) for `sme`, QWERTY otherwise.
pub(super) fn default_layout(lang: &str) -> &'static str {
    match lang {
        "tam" => "tamil99",
        "sme" => "se",
        _ => "qwerty",
    }
}

/// The pool the `keyboard` stream uses: the named layout, else the language's default layout (`default_layout`).
pub(super) fn keyboard_pool(cfg: &Config, lang: &str) -> SubstitutionPool {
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
pub(super) fn pick(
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
pub(super) fn one_edit(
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
pub(super) fn osa<T: PartialEq>(a: &[T], b: &[T]) -> usize {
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
pub(super) enum Stream {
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

    pub(super) fn name(self) -> &'static str {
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
    pub(super) fn label(self) -> String {
        match self {
            Stream::OwnPairs => "own-pairs (coverage ceiling)".to_string(),
            s => s.name().to_string(),
        }
    }

    /// Streams from a comma list such as `uniform,phonetic`; `all` is every stream.
    pub(super) fn parse_list(list: &str) -> Vec<Stream> {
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

    pub(super) fn from_env() -> Vec<Stream> {
        Stream::parse_list(
            &std::env::var("SPELLER_MEASURE_STREAMS").unwrap_or_else(|_| "uniform".into()),
        )
    }
}

/// Test-only sound neighbours for the `phonetic` stream, each pair both ways; sources in `SOUND_NEIGHBOUR_SOURCES`.
pub(super) const SOUND_NEIGHBOURS: &[(&str, &str)] = &[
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
pub(super) const SOUND_NEIGHBOUR_SOURCES: &str = "voicing, place and affricate rows (p/b to c/s) and vowel height and rounding rows (i/y to a/e): the IPA chart (Handbook of the International Phonetic Association, 1999); digraph rows (sh/s to ng/n): Wikipedia, Digraph (orthography); doubled-vowel rows (aa/a to oo/o): Wikipedia, Vowel length";

/// Rows of `SOUND_NEIGHBOURS` that overlap the corrector's multigraph and geminate pair sources.
pub(super) const OVERLAPS_OWN_SOURCES: &[&str] =
    &["sh", "ch", "ph", "th", "kh", "ng", "aa", "ee", "oo"];

/// Every `(from, to)` swap the grammar's phonetic pairs state, both ways for a bidirectional pair.
pub(super) fn own_swaps(project: &Path) -> Vec<(String, String)> {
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

pub(super) fn sound_neighbour_swaps() -> Vec<(String, String)> {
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
pub(super) fn segment_typo(
    rng: &mut Rng,
    word: &str,
    swaps: &[(String, String)],
) -> Option<String> {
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
pub(super) struct RealTypo {
    pub(super) typo: String,
    pub(super) correct: String,
    pub(super) tag: String,
}

/// Rows of `typo<TAB>correct<TAB>tag`; comment lines and rows without a tag column are dropped.
pub(super) fn parse_real_typos(text: &str) -> Vec<RealTypo> {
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
pub(super) fn is_gradation_tag(tag: &str) -> bool {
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
pub(super) fn is_vowel_tag(tag: &str) -> bool {
    tag.contains("_vowel")
}

/// The recorded list from `SPELLER_MEASURE_REAL_TYPOS`, else from the documented fetch step (`rust/tools/fetch-sme-typos.ps1`, pinned commit and checksum, never committed). `None` with a printed reason when it cannot be had, so the real stream skips and the run never fails on a missing network.
pub(super) fn real_typos_from_env() -> Option<Vec<RealTypo>> {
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
pub(super) const REAL_TYPO_LANG: &str = "sme";

/// What a stream needs to make a typo for the grammar being measured.
pub(super) struct Typist {
    pub(super) own: Vec<(String, String)>,
    pub(super) neighbours: Vec<(String, String)>,
    /// The pool of the `keyboard` stream.
    pub(super) keyboard: SubstitutionPool,
}

impl Typist {
    /// The typo for `word` on a generated stream, or `None` when the stream has no change for it.
    pub(super) fn typo(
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
