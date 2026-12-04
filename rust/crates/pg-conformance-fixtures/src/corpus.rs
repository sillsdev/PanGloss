//! Fail-closed access to the PRIVATE real-language corpora under `samples/data/`, declared by
//! `rust/tools/corpus-manifest.json`.
//!
//! # The false-success path this closes
//! The corpora are intentionally untracked, and corpus-dependent tests are `#[ignore]`d. The
//! conventional guard is skip-if-absent:
//!
//! ```ignore
//! let Some(g) = load_grammar() else {
//!     eprintln!("skipping: corpus not present");
//!     return;                 // <-- reports SUCCESS having measured nothing
//! };
//! ```
//!
//! In a fresh worktree `samples/data/` does not exist at all, so every such test passes while
//! testing no corpus data. That is not hypothetical: it happened repeatedly in this repo's own
//! agent worktrees, and it is the second false-success path this module exists to close.
//!
//! # The contract
//! `required` reads `PANGLOSS_CORPUS_REQUIRED`, which `rust/tools/pg.ps1 -Mode corpus-test` sets
//! after validating every required manifest path. When it is on, `path` PANICS on a missing input
//! instead of returning `None`, so a corpus suite cannot exit successfully with missing inputs.
//! When it is off, behaviour is unchanged and ordinary fixture-independent runs are unaffected.
//!
//! Tests should also call `record_cases` with the number of corpus cases they actually executed.
//! The front end rejects a successful cargo exit whose total executed-case count is zero — a suite
//! that compiles, runs, and exercises nothing is a failure, not a pass.

use std::path::{Path, PathBuf};

/// Env var the managed `corpus-test` mode sets. Any value other than `0`/`false`/empty enables
/// required mode.
pub const REQUIRED_ENV: &str = "PANGLOSS_CORPUS_REQUIRED";

/// Prefix of the machine-readable line `record_cases` emits.
pub const CASE_COUNT_PREFIX: &str = "PANGLOSS_CORPUS_CASES";

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// Env var that names the shared corpus root explicitly.
pub const ROOT_ENV: &str = "PANGLOSS_CORPUS_ROOT";

/// The shared corpus location every worktree reads when `PANGLOSS_CORPUS_ROOT` is unset: a cache
/// directory outside every checkout (`$XDG_CACHE_HOME/pangloss/corpus`, else
/// `~/.cache/pangloss/corpus`; `%LOCALAPPDATA%\pangloss\corpus` on Windows). Mirrors
/// `Get-CorpusRoot` in `rust/tools/_common.ps1`; populate it with `rust/tools/corpus-populate.ps1`.
pub fn default_corpus_root() -> PathBuf {
    let env_dir = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(windows) {
        env_dir("LOCALAPPDATA").unwrap_or_else(|| {
            env_dir("USERPROFILE")
                .unwrap_or_default()
                .join("AppData")
                .join("Local")
        })
    } else {
        env_dir("XDG_CACHE_HOME")
            .unwrap_or_else(|| env_dir("HOME").unwrap_or_default().join(".cache"))
    };
    base.join("pangloss").join("corpus")
}

/// `PANGLOSS_CORPUS_ROOT` when set, else the shared default. Never a path inside the worktree, so a
/// fresh worktree reads the same corpus as the main clone instead of copying gigabytes.
pub fn corpus_root() -> PathBuf {
    match std::env::var(ROOT_ENV) {
        Ok(root) if !root.trim().is_empty() => PathBuf::from(root),
        _ => default_corpus_root(),
    }
}

const POPULATE_HINT: &str =
    "populate it once for every worktree with `pwsh -File rust/tools/corpus-populate.ps1` (see docs/design/shared-corpus.md), or set PANGLOSS_CORPUS_ROOT";

/// Whether a missing corpus input must be a hard failure rather than a skip.
pub fn required() -> bool {
    match std::env::var(REQUIRED_ENV) {
        Ok(v) => {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "false")
        }
        Err(_) => false,
    }
}

/// Env var that opts a run into skipping missing corpus inputs. Absent, a missing input fails loudly.
pub const OPTIONAL_ENV: &str = "PANGLOSS_CORPUS_OPTIONAL";

/// Whether the caller explicitly accepted that missing corpus inputs are skipped (`path` returns
/// `None`). Any value other than empty, `0` or `false` opts in.
pub fn optional() -> bool {
    match std::env::var(OPTIONAL_ENV) {
        Ok(v) => {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "false")
        }
        Err(_) => false,
    }
}

/// A corpus file's path when present.
///
/// # Panics
/// When the file is absent, unless `PANGLOSS_CORPUS_OPTIONAL` is set (an explicit opt-out; there is
/// no silent skip). The message names the file, the resolved root and how to populate it, because
/// the usual symptom otherwise is a mysteriously-passing suite. `PANGLOSS_CORPUS_REQUIRED` (set by
/// `pg.ps1 -Mode corpus-test`) overrides the opt-out.
pub fn path(relative: &str) -> Option<PathBuf> {
    let candidate = corpus_root().join(relative);
    if candidate.is_file() {
        return Some(candidate);
    }
    if required() || !optional() {
        panic!(
            "corpus input missing: {relative}\n  \
             resolved to: {}\n  \
             corpus root: {} -- {POPULATE_HINT}\n  \
             This is a hard failure, not a skip. To skip missing inputs on purpose set \
             {OPTIONAL_ENV}=1 (ignored when {REQUIRED_ENV} is set).",
            candidate.display(),
            corpus_root().display()
        );
    }
    None
}

/// `path`, but always a hard failure when absent regardless of required mode. Use in a test that
/// is meaningless without its corpus and is only ever run deliberately.
pub fn require(relative: &str) -> PathBuf {
    let candidate = corpus_root().join(relative);
    assert!(
        candidate.is_file(),
        "corpus input absent: {relative}\n  resolved to: {}\n  \
         This test was requested explicitly, so it fails rather than reporting a pass it did not \
         earn. Corpus root: {}; {POPULATE_HINT}.",
        candidate.display(),
        corpus_root().display()
    );
    candidate
}

/// Every role the manifest uses for a grammar input, whatever the file format behind it.
const GRAMMAR_ROLES: &[&str] = &["grammar", "grammar-fwdata", "grammar-snapshot"];

/// The grammar input for a named corpus, resolved through the manifest.
///
/// Callers name the corpus, not the file: `grammar_for("indonesian")` rather than
/// `require("indonesian-hc.xml")`. Which file backs a grammar, and in which format, is the
/// manifest's to state -- a caller that writes the path instead makes the manifest advisory and
/// has to be edited alongside it whenever the input changes.
///
/// # Panics
/// When the corpus is not declared, declares no required grammar input, or that input is absent.
/// An explicitly requested corpus test must fail rather than report a pass it did not earn.
pub fn grammar_for(logical_name: &str) -> PathBuf {
    require(&declared_file(logical_name, |file| {
        file.required && GRAMMAR_ROLES.contains(&file.role.as_str())
    }))
}

/// The word list for a named corpus, resolved through the manifest. See [`grammar_for`].
///
/// # Panics
/// On the same conditions as [`grammar_for`].
pub fn words_for(logical_name: &str) -> PathBuf {
    require(&declared_file(logical_name, |file| {
        file.required && file.role == "corpus"
    }))
}

/// The one manifest-declared path for `logical_name` matching `wanted`.
fn declared_file(logical_name: &str, wanted: impl Fn(&CorpusFile) -> bool) -> String {
    let manifest =
        load_manifest().unwrap_or_else(|error| panic!("corpus manifest unreadable: {error}"));
    let entry = manifest
        .corpora
        .iter()
        .find(|corpus| corpus.logical_name == logical_name)
        .unwrap_or_else(|| {
            panic!(
                "no corpus named {logical_name:?} in {}; declared: {}",
                manifest_path().display(),
                manifest
                    .corpora
                    .iter()
                    .map(|corpus| corpus.logical_name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        });
    let matches: Vec<&CorpusFile> = entry.files.iter().filter(|file| wanted(file)).collect();
    match matches.as_slice() {
        [file] => file.path.clone(),
        [] => panic!(
            "{logical_name} declares no required input of the role this caller asked for; it \
             declares: {}",
            entry
                .files
                .iter()
                .map(|file| format!("{} ({})", file.path, file.role))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        several => panic!(
            "{logical_name} declares {} inputs of that role ({}); the manifest must name exactly \
             one so a caller never has to choose",
            several.len(),
            several
                .iter()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Emit the machine-readable executed-case count the managed front end checks.
///
/// `label` should identify the suite (typically the test-function name). Call it once per test with
/// the number of corpus cases actually exercised — words analyzed, grammars compiled, whatever the
/// suite's unit is. Zero is legal to report and is exactly what the front end rejects.
pub fn record_cases(label: &str, cases: usize) {
    println!("{CASE_COUNT_PREFIX} {label} {cases}");
}

// --- Manifest ------------------------------------------------------------------------------------

/// Word-list hazard metadata for a `role: "corpus"` file, so a reader (or a future automated
/// slicer) does not have to rediscover hazards already found by hand -- e.g. the amharic-words.txt
/// bug where `head -3` silently returns three unanalyzable English glosses instead of a
/// build/recall failure.
///
/// This is descriptive metadata, not an enforced contract: nothing in this crate currently slices
/// a word list using it. It exists so the facts (line endings, a non-word header, an expected
/// analyzable count) live next to the file they describe instead of only in a point-in-time audit
/// doc that can drift.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct WordList {
    /// Exact line-ending discipline the file is expected to have: `"LF"`, `"CRLF"`, or `"mixed"`.
    pub line_ending: String,
    /// Number of leading lines that are NOT surface words (e.g. an English-gloss header) and must
    /// be skipped before treating "the first N lines" as a word sample. Zero when the file has no
    /// such header.
    #[serde(default)]
    pub skip_leading_lines: u32,
    /// Free-text account of known hazards beyond the header: alphabet-invalid characters (a
    /// symbol the grammar's char table does not define), embedded gloss/metalinguistic
    /// contamination, or anything else that makes a line an implausible surface word. Required
    /// (non-empty) whenever `skip_leading_lines` is nonzero, so the skip is never undocumented.
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct CorpusFile {
    pub path: String,
    pub role: String,
    pub required: bool,
    /// Present only for `role: "corpus"` files; see `WordList`.
    #[serde(default)]
    pub word_list: Option<WordList>,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct CorpusEntry {
    pub logical_name: String,
    pub purpose: String,
    pub files: Vec<CorpusFile>,
    #[serde(default)]
    pub requiring_tests: Vec<String>,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct Manifest {
    pub schema_version: u16,
    pub corpora: Vec<CorpusEntry>,
}

pub fn manifest_path() -> PathBuf {
    repo_root()
        .join("rust")
        .join("tools")
        .join("corpus-manifest.json")
}

/// Parse the committed manifest. Errors are returned rather than panicked so a validation test can
/// assert on them.
pub fn load_manifest() -> Result<Manifest, String> {
    let path = manifest_path();
    let text =
        std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("parse {}: {e}", path.display()))
}

/// Structural checks that hold with or without any corpus present, so they run in CI.
pub fn validate_manifest(m: &Manifest) -> Vec<String> {
    let mut problems = Vec::new();
    if m.schema_version != 1 {
        problems.push(format!("unsupported schema_version {}", m.schema_version));
    }
    if m.corpora.is_empty() {
        problems.push("manifest declares no corpora".to_owned());
    }
    let mut seen_names = std::collections::BTreeSet::new();
    let mut seen_paths = std::collections::BTreeSet::new();
    for c in &m.corpora {
        if !seen_names.insert(c.logical_name.clone()) {
            problems.push(format!("duplicate logical_name {}", c.logical_name));
        }
        if c.purpose.trim().len() < 20 {
            problems.push(format!(
                "{}: purpose must actually explain what the corpus is for",
                c.logical_name
            ));
        }
        if c.files.is_empty() {
            problems.push(format!("{}: declares no files", c.logical_name));
        }
        if !c.files.iter().any(|f| f.required) {
            problems.push(format!(
                "{}: no required file -- an all-optional corpus cannot fail closed",
                c.logical_name
            ));
        }
        if c.requiring_tests.is_empty() {
            problems.push(format!(
                "{}: no requiring_tests -- a reader cannot tell what breaks when it is missing",
                c.logical_name
            ));
        }
        for f in &c.files {
            if !seen_paths.insert(f.path.clone()) {
                problems.push(format!("duplicate file path {}", f.path));
            }
            let p = Path::new(&f.path);
            if p.is_absolute() || f.path.contains("..") {
                problems.push(format!(
                    "{}: file path must be relative to the corpus root and must not escape it: {}",
                    c.logical_name, f.path
                ));
            }
            if f.role.trim().is_empty() {
                problems.push(format!("{}: file {} has no role", c.logical_name, f.path));
            }
            if let Some(wl) = &f.word_list {
                if f.role != "corpus" {
                    problems.push(format!(
                        "{}: file {} has a word_list but role is {:?}, not \"corpus\"",
                        c.logical_name, f.path, f.role
                    ));
                }
                if !matches!(wl.line_ending.as_str(), "LF" | "CRLF" | "mixed") {
                    problems.push(format!(
                        "{}: file {} word_list.line_ending must be LF, CRLF, or mixed, got {:?}",
                        c.logical_name, f.path, wl.line_ending
                    ));
                }
                if wl.skip_leading_lines > 0 && wl.notes.trim().is_empty() {
                    problems.push(format!(
                        "{}: file {} has skip_leading_lines > 0 but no notes explaining why",
                        c.logical_name, f.path
                    ));
                }
            }
        }
    }
    problems
}

/// A `requiring_tests` entry parsed into the source location that must contain it.
///
/// Two forms are accepted, mirroring how these suites are actually invoked:
/// - `pg-<crate> --test <target> [<test_fn>]` — an integration test file under
///   `rust/crates/<crate>/tests/<target>.rs`, optionally narrowed to one test function in it.
///   `<target>` is the file stem, which a harness may absorb as a module; run it with
///   `pg.ps1 -TestTarget <target>`, which resolves the harness, not with cargo's `--test`.
/// - `pg-<crate> (lib) <module_path>::<test_fn>` — a unit test inside `rust/crates/<crate>/src/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequiringTest {
    Integration {
        crate_name: String,
        target: String,
        test_fn: Option<String>,
    },
    LibUnit {
        crate_name: String,
        test_fn: String,
    },
}

/// Parse one `requiring_tests` entry. An unrecognized shape is an error rather than a skip: a
/// spec this cannot parse is a spec nothing can resolve, which is the state that let a named gate
/// go missing unnoticed.
pub fn parse_requiring_test(spec: &str) -> Result<RequiringTest, String> {
    let fields: Vec<&str> = spec.split_whitespace().collect();
    let unrecognized = || {
        format!(
            "unrecognized requiring_tests form {spec:?}; expected \
             \"pg-<crate> --test <target> [<test_fn>]\" or \
             \"pg-<crate> (lib) <module>::<test_fn>\""
        )
    };
    let crate_name = fields.first().ok_or_else(unrecognized)?;
    if !crate_name.starts_with("pg-") {
        return Err(unrecognized());
    }
    match fields.get(1).copied() {
        Some("--test") => {
            let target = fields.get(2).ok_or_else(unrecognized)?;
            if fields.len() > 4 {
                return Err(unrecognized());
            }
            Ok(RequiringTest::Integration {
                crate_name: (*crate_name).to_owned(),
                target: (*target).to_owned(),
                test_fn: fields.get(3).map(|f| (*f).to_owned()),
            })
        }
        Some("(lib)") => {
            let path = fields.get(2).ok_or_else(unrecognized)?;
            if fields.len() != 3 {
                return Err(unrecognized());
            }
            let test_fn = path.rsplit("::").next().filter(|f| !f.is_empty());
            Ok(RequiringTest::LibUnit {
                crate_name: (*crate_name).to_owned(),
                test_fn: test_fn.ok_or_else(unrecognized)?.to_owned(),
            })
        }
        _ => Err(unrecognized()),
    }
}

/// `rust/crates`, the root every `requiring_tests` entry resolves against.
pub fn crates_root() -> PathBuf {
    repo_root().join("rust").join("crates")
}

/// Every `requiring_tests` entry that does not name a test present under `crates_root`; empty
/// means every declared gate exists.
///
/// Validating the *shape* of these entries is not enough. `aweti` declared
/// `pg-foma --test compose_recall_aweti_gate` — a well-shaped name matching no test in any branch
/// of this repository's history — so a corpus whose whole purpose is failing closed on absent
/// inputs pointed at a gate that could never run. Pinned by
/// `a_phantom_requiring_test_is_reported_against_a_synthetic_tree`.
pub fn unresolvable_requiring_tests(m: &Manifest, crates_root: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    for c in &m.corpora {
        for spec in &c.requiring_tests {
            let parsed = match parse_requiring_test(spec) {
                Ok(p) => p,
                Err(e) => {
                    problems.push(format!("{}: {e}", c.logical_name));
                    continue;
                }
            };
            if let Err(e) = resolve_requiring_test(&parsed, crates_root) {
                problems.push(format!("{}: {spec:?} {e}", c.logical_name));
            }
        }
    }
    problems
}

fn resolve_requiring_test(parsed: &RequiringTest, crates_root: &Path) -> Result<(), String> {
    match parsed {
        RequiringTest::Integration {
            crate_name,
            target,
            test_fn,
        } => {
            let file = crates_root
                .join(crate_name)
                .join("tests")
                .join(format!("{target}.rs"));
            let text = std::fs::read_to_string(&file)
                .map_err(|_| format!("names no such test target: {}", file.display()))?;
            match test_fn {
                Some(name) if !defines_fn(&text, name) => Err(format!(
                    "names test function {name:?}, absent from {}",
                    file.display()
                )),
                _ => Ok(()),
            }
        }
        RequiringTest::LibUnit {
            crate_name,
            test_fn,
        } => {
            let src = crates_root.join(crate_name).join("src");
            let mut sources = Vec::new();
            collect_rs_files(&src, &mut sources);
            if sources.is_empty() {
                return Err(format!(
                    "names no such crate source tree: {}",
                    src.display()
                ));
            }
            let found = sources
                .iter()
                .filter_map(|f| std::fs::read_to_string(f).ok())
                .any(|text| defines_fn(&text, test_fn));
            if found {
                Ok(())
            } else {
                Err(format!(
                    "names test function {test_fn:?}, absent from {}",
                    src.display()
                ))
            }
        }
    }
}

/// Textual, not a parse: it only has to distinguish a real test name from a name nothing defines.
fn defines_fn(text: &str, name: &str) -> bool {
    text.contains(&format!("fn {name}("))
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Every required manifest path missing under `root`; empty means all are present. Pinned by
/// `a_missing_required_file_is_reported_against_a_synthetic_manifest`.
pub fn missing_required_under(m: &Manifest, root: &Path) -> Vec<String> {
    let mut missing = Vec::new();
    for c in &m.corpora {
        for f in c.files.iter().filter(|f| f.required) {
            if !root.join(&f.path).is_file() {
                missing.push(format!("{}:{}", c.logical_name, f.path));
            }
        }
    }
    missing
}

#[cfg(test)]
mod tests;
