//! Shared dual-root discovery + `words.yaml` parsing + oracle-replay helper for this repo's
//! conformance fixtures, per `docs/conformance-staging-plan.md`. One helper, used by every test
//! that walks `conformance/**` and/or `conformance-staging/**`, so the path logic and the
//! `words.yaml` schema are defined exactly once rather than duplicated per test file (the plan
//! doc's explicit requirement).
//!
//! The two roots:
//! - `conformance/**` — a clone of `sillsdev/fieldworks-parser-conformance` at the commit
//!   `conformance.commit` names (gitignored; `pwsh rust/tools/conformance.ps1` fetches it), or the
//!   directory `HC_CONFORMANCE_SUITE` points at, the permanent home for every fixture. ([`Root::Machine`] keeps its name from when this was
//!   `machine/conformance`: its `machine:` label is baked into fixture keys elsewhere, such as
//!   `pg-foma-backend`'s `fixture_coverage.rs`.)
//! - `conformance-staging/**` — this repo, committed, for fixtures that pin a bug/pathology
//!   immediately, ahead of upstream acceptance. See `docs/conformance-staging-plan.md`.
//!
//! The staging root may be absent. The suite may not: a run that claims `all` and finds no suite
//! panics with the command that fetches it, instead of discovering staged fixtures alone and passing.
//!
//! # A run must claim its scope
//! `discover` covers whichever roots the run CLAIMED, via `SCOPE_ENV`, and there is no default:
//! `local` is this repo's staged fixtures alone, `all` is those plus every upstream fixture. Those
//! are different claims, so an unclaimed run panics instead of picking one -- read `SCOPE_ENV`'s
//! own doc for why silently picking either is worse than refusing.

pub mod case_set;
pub mod corpus;

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Which of the two fixture roots a fixture was found under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Root {
    /// `conformance/**`.
    Machine,
    /// `conformance-staging/**`.
    Staging,
}

impl Root {
    pub fn label(self) -> &'static str {
        match self {
            Root::Machine => "machine",
            Root::Staging => "staging",
        }
    }
}

/// One discovered fixture directory (holds `grammar.xml` + `words.yaml`, and — staged fixtures
/// only — `STAGING.md`).
#[derive(Debug, Clone)]
pub struct FixtureRef {
    pub root: Root,
    /// `"edge-cases"` or `"languages"`.
    pub category: String,
    pub name: String,
    pub dir: PathBuf,
}

impl FixtureRef {
    /// The `(category, name)` identity the graduation guard keys on — a fixture accepted upstream
    /// under the same category+name as a staged copy is a collision regardless of root.
    pub fn key(&self) -> (String, String) {
        (self.category.clone(), self.name.clone())
    }

    pub fn grammar_path(&self) -> PathBuf {
        self.dir.join("grammar.xml")
    }

    pub fn words_yaml_path(&self) -> PathBuf {
        self.dir.join("words.yaml")
    }

    pub fn staging_md_path(&self) -> PathBuf {
        self.dir.join("STAGING.md")
    }

    /// A stable label for assertion messages: `"<root>:<category>/<name>"`.
    pub fn label(&self) -> String {
        format!("{}:{}/{}", self.root.label(), self.category, self.name)
    }

    pub fn load_grammar_xml(&self) -> String {
        std::fs::read_to_string(self.grammar_path())
            .unwrap_or_else(|e| panic!("{}: read grammar.xml: {e}", self.dir.display()))
    }

    /// `grammar.xml` loaded with the fixture's `morpher:` block applied, so a `pg_parse::Morpher`
    /// built from it runs under the settings the fixture's expectations were observed under.
    /// Loading the XML with `pg_grammar::load` directly runs every fixture at the defaults;
    /// [`replay_against_oracle`] reports that as a mismatch for a fixture with a block.
    pub fn load_grammar(&self) -> pg_grammar_model::model::Grammar {
        self.load_grammar_with_settings(&self.load_words_yaml().morpher)
    }

    /// Load the source grammar and apply exactly one run's settings. Callers use this separately
    /// for each variant so variants always start at engine defaults and never inherit base values.
    pub fn load_grammar_with_settings(
        &self,
        settings: &MorpherSettings,
    ) -> pg_grammar_model::model::Grammar {
        let mut grammar = pg_grammar::load(&self.load_grammar_xml())
            .unwrap_or_else(|e| panic!("{}: grammar failed to load: {e}", self.label()));
        settings.apply_to(&mut grammar);
        grammar
    }

    pub fn load_words_yaml(&self) -> WordsYaml {
        let text = std::fs::read_to_string(self.words_yaml_path())
            .unwrap_or_else(|e| panic!("{}: read words.yaml: {e}", self.dir.display()));
        serde_yaml::from_str(&text)
            .unwrap_or_else(|e| panic!("{}: parse words.yaml: {e}", self.dir.display()))
    }
}

/// Repo root, two levels up from this crate's manifest dir (`rust/crates/pg-conformance-fixtures`).
fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// Names a local suite copy to use instead of `conformance/`; the pin in `conformance.commit` is not checked for it.
pub const SUITE_ENV: &str = "HC_CONFORMANCE_SUITE";

/// The conformance suite checkout: `HC_CONFORMANCE_SUITE` when set, otherwise the clone of
/// `sillsdev/fieldworks-parser-conformance` at `conformance/` in the repository root. Every test
/// that names a suite file goes through this, so the suite's location is written once.
pub fn suite_root() -> PathBuf {
    match std::env::var_os(SUITE_ENV) {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => repo_root().join("conformance"),
    }
}

/// Removes every `<CompoundingRule>` and its stratum references from a grammar document, for controls whose subject is not compounding.
pub fn grammar_xml_without_compounding_rules(xml: &str) -> String {
    let mut xml = xml.to_string();
    while let Some(start) = xml.find("<CompoundingRule id=\"") {
        let id_start = start + "<CompoundingRule id=\"".len();
        let id = xml[id_start..id_start + xml[id_start..].find('"').unwrap()].to_string();
        let end =
            start + xml[start..].find("</CompoundingRule>").unwrap() + "</CompoundingRule>".len();
        xml.replace_range(start..end, "");
        xml = xml
            .replace(&format!(" {id} "), " ")
            .replace(&format!(" {id}\""), "\"")
            .replace(&format!("\"{id} "), "\"");
    }
    xml
}

/// Takes every rewrite that deletes or narrows a segment out of the strata's rule lists, for controls whose subject is not deletion.
pub fn drop_segment_deletions(grammar: &mut pg_grammar_model::model::Grammar) {
    use pg_grammar_model::model::PhonRuleDef;
    let dropped: Vec<_> = grammar
        .prules
        .iter()
        .enumerate()
        .filter(|(_, rule)| match rule {
            PhonRuleDef::Rewrite(rule) => rule
                .subrules
                .iter()
                .any(|sub| sub.rhs.nodes.len() < rule.lhs.nodes.len()),
            _ => false,
        })
        .map(|(index, _)| pg_grammar_model::model::PRuleId(index as u32))
        .collect();
    for stratum in &mut grammar.strata {
        stratum.prules.retain(|id| !dropped.contains(id));
    }
}

/// Panics with the exact command that fetches the suite when `suite_root()` is not a directory: a test run that needs the suite never passes without it.
fn require_suite_present() {
    let root = suite_root();
    if root.is_dir() {
        return;
    }
    panic!(
        "the conformance suite is not at {}.\n\nFetch it at the commit conformance.commit pins:\n    \
         pwsh rust/tools/conformance.ps1\nor point {SUITE_ENV} at a local checkout of \
         sillsdev/fieldworks-parser-conformance. This is a failure, not a skip: a run that finds no \
         suite would otherwise pass over the staged fixtures alone.",
        root.display()
    );
}

pub fn staging_root() -> PathBuf {
    repo_root().join("conformance-staging")
}

fn scan_one_root(root_dir: &Path, root: Root, out: &mut Vec<FixtureRef>) {
    if !root_dir.is_dir() {
        return;
    }
    for category in ["edge-cases", "languages"] {
        scan_one_category(root_dir, root, category, out);
    }
}

fn scan_one_category(root_dir: &Path, root: Root, category: &str, out: &mut Vec<FixtureRef>) {
    let cat_dir = root_dir.join(category);
    let Ok(read) = std::fs::read_dir(&cat_dir) else {
        return;
    };
    let mut entries: Vec<_> = read.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() && path.join("grammar.xml").is_file() && path.join("words.yaml").is_file()
        {
            out.push(FixtureRef {
                root,
                category: category.to_string(),
                name: entry.file_name().to_string_lossy().into_owned(),
                dir: path,
            });
        }
    }
}

/// `conformance-staging/filter-passes/**` — a THIRD staging-only category (candidate-filter-pass
/// fixtures) that neither `discover`/`discover_scoped` nor the upstream C# harness's
/// `Fixture.DiscoverAll` ever scans (both are fixed to `languages`/`edge-cases`). A caller needing
/// every staged fixture regardless of category must combine this with [`discover_scoped`]; see
/// [`all_staged_fixtures`].
pub fn discover_filter_passes() -> Vec<FixtureRef> {
    let mut out = Vec::new();
    scan_one_category(&staging_root(), Root::Staging, "filter-passes", &mut out);
    out
}

/// Every fixture under `conformance-staging/**`, across all three categories
/// (`edge-cases`/`languages`/`filter-passes`) — the complete staged set a provenance/ratchet gate
/// needs, which plain [`discover_scoped`] (`ConformanceScope::Local`) alone does not cover.
pub fn all_staged_fixtures() -> Vec<FixtureRef> {
    let mut fixtures = discover_scoped(ConformanceScope::Local);
    fixtures.extend(discover_filter_passes());
    fixtures
}

/// Which fixtures a conformance run covers. There is deliberately **no default**: see
/// [`SCOPE_ENV`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConformanceScope {
    /// `conformance-staging/**` only — this repo's own fixtures, nothing from upstream.
    Local,
    /// Both roots.
    All,
}

impl ConformanceScope {
    /// The wire name a caller claims, and what `SCOPE_ENV` is set to.
    pub fn label(self) -> &'static str {
        match self {
            ConformanceScope::Local => "local",
            ConformanceScope::All => "all",
        }
    }

    /// Parses a claimed scope. No catch-all arm, and no fallback for an unrecognized value.
    pub fn parse(value: &str) -> Result<Self, String> {
        match value.trim() {
            "local" => Ok(ConformanceScope::Local),
            "all" => Ok(ConformanceScope::All),
            other => Err(format!(
                "{SCOPE_ENV} is set to {other:?}, which is not a scope. Set it to \"local\" \
                 (conformance-staging only) or \"all\" (both roots)."
            )),
        }
    }
}

/// The variable a conformance run claims its scope in. **Unset is an error, never a default.**
///
/// A conformance result is only meaningful alongside what it covered: "green" over this repo's
/// staged fixtures alone and "green" over those plus every upstream fixture are different claims,
/// and silently picking either one lets a run report the stronger claim while having done the
/// weaker work. So there is no fallback — an unclaimed run refuses rather than guessing, the same
/// fail-closed rule the corpus gate applies to its own declared inputs.
///
/// `rust/tools/pg.ps1 -Mode conformance-test -Scope local|all` sets this; `-Mode test` and
/// `-Mode corpus-test` claim `all` explicitly and record it in the preflight, which is a claim made
/// by the mode rather than a default hidden in here.
pub const SCOPE_ENV: &str = "PANGLOSS_CONFORMANCE_SCOPE";

/// The scope this run claimed. Panics if unclaimed or unrecognized — a test binary reaching
/// fixture discovery without a scope has no correct set to return, and returning either one would
/// be the silent guess this exists to prevent.
pub fn claimed_scope() -> ConformanceScope {
    scope_from_env_value(std::env::var(SCOPE_ENV).ok().as_deref())
        .unwrap_or_else(|error| panic!("{error}"))
}

/// The claim decision, as a pure function of what the environment held: `None` is an absent
/// variable. Split out from [`claimed_scope`] so both refusals — unclaimed and unrecognized — are
/// testable without mutating a process-wide variable under a parallel test runner.
pub fn scope_from_env_value(value: Option<&str>) -> Result<ConformanceScope, String> {
    match value {
        Some(value) => ConformanceScope::parse(value),
        None => Err(format!(
            "{SCOPE_ENV} is not set, so this run has not said which fixtures it covers. Run it \
             through `rust/tools/pg.ps1 -Mode conformance-test -Scope local` (this repo's staged \
             fixtures only) or `-Scope all` (those plus every upstream fixture). There is no \
             default on purpose: a green run must say what it covered."
        )),
    }
}

/// Discover every fixture in scope, sorted deterministically within each root/category. The scope
/// is the one this run claimed ([`SCOPE_ENV`]); this function panics rather than guess when none
/// was claimed.
pub fn discover() -> Vec<FixtureRef> {
    discover_scoped(claimed_scope())
}

/// Discover every fixture under `scope`, sorted deterministically within each root/category. Takes
/// the scope explicitly, for callers that already know it and for testing the scoping itself.
pub fn discover_scoped(scope: ConformanceScope) -> Vec<FixtureRef> {
    let mut out = Vec::new();
    match scope {
        ConformanceScope::Local => {}
        ConformanceScope::All => {
            require_suite_present();
            scan_one_root(&suite_root(), Root::Machine, &mut out);
        }
    }
    scan_one_root(&staging_root(), Root::Staging, &mut out);
    out
}

/// One cell of a merged suite case: the suite folds several single-purpose grammars into one document, suffixing every id of a cell with `_<suffix>` and giving it its own letters.
///
/// A test written against a cell's original spelling states words and ids in the original letters; `word` and `id` translate them, and the `load_*` methods hand back the cell alone, as the grammar it was before the merge.
#[derive(Debug, Clone, Copy)]
pub struct SuiteCell {
    /// The `edge-cases/` case that holds the cell.
    pub case: &'static str,
    /// The id suffix of every element of the cell, without the leading underscore.
    pub suffix: &'static str,
    /// `(original, cell)` representations for the letters the cell does not keep.
    pub letters: &'static [(&'static str, &'static str)],
}

impl SuiteCell {
    pub fn fixture(&self) -> FixtureRef {
        require_fixture("edge-cases", self.case)
    }

    /// `base` as the cell's id, e.g. `cr1` as `cr1_prefix-zone`.
    pub fn id(&self, base: &str) -> String {
        format!("{}_{}", base, self.suffix)
    }

    /// `word` with every original representation replaced by the cell's, the longest original first.
    pub fn word(&self, word: &str) -> String {
        let mut by_length: Vec<_> = self.letters.iter().collect();
        by_length.sort_by_key(|(from, _)| std::cmp::Reverse(from.len()));
        let mut out = String::new();
        let mut rest = word;
        'next: while !rest.is_empty() {
            for (from, to) in &by_length {
                if let Some(tail) = rest.strip_prefix(from) {
                    out.push_str(to);
                    rest = tail;
                    continue 'next;
                }
            }
            let c = rest.chars().next().unwrap();
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
        out
    }

    /// The case's `grammar.xml` with every other cell's elements removed.
    pub fn load_grammar_xml(&self) -> String {
        isolate_cell(&self.fixture().load_grammar_xml(), self.suffix)
    }

    pub fn load_grammar(&self) -> pg_grammar_model::model::Grammar {
        let fixture = self.fixture();
        let mut grammar = pg_grammar::load(&self.load_grammar_xml()).unwrap_or_else(|e| {
            panic!(
                "{}: cell {} failed to load: {e}",
                fixture.label(),
                self.suffix
            )
        });
        fixture.load_words_yaml().morpher.apply_to(&mut grammar);
        grammar
    }

    /// The case's expected rows for the words this cell's letters can spell.
    pub fn load_words_yaml(&self) -> WordsYaml {
        let mut yaml = self.fixture().load_words_yaml();
        let grammar = self.load_grammar();
        let table = &grammar.char_tables[0];
        yaml.words
            .retain(|entry| pg_grammar::segment::segment(table, &entry.word).is_ok());
        yaml
    }
}

/// A suite case, or one cell of a merged one, behind a single set of loaders so a test can name either.
#[derive(Debug, Clone)]
pub enum CaseRef {
    Whole(FixtureRef),
    Cell(SuiteCell),
}

impl CaseRef {
    pub fn load_grammar_xml(&self) -> String {
        match self {
            CaseRef::Whole(fixture) => fixture.load_grammar_xml(),
            CaseRef::Cell(cell) => cell.load_grammar_xml(),
        }
    }

    pub fn load_grammar(&self) -> pg_grammar_model::model::Grammar {
        match self {
            CaseRef::Whole(fixture) => fixture.load_grammar(),
            CaseRef::Cell(cell) => cell.load_grammar(),
        }
    }

    pub fn load_words_yaml(&self) -> WordsYaml {
        match self {
            CaseRef::Whole(fixture) => fixture.load_words_yaml(),
            CaseRef::Cell(cell) => cell.load_words_yaml(),
        }
    }

    /// `word` in the letters the caller wrote it in, as this case spells it.
    pub fn word(&self, word: &str) -> String {
        match self {
            CaseRef::Whole(_) => word.to_string(),
            CaseRef::Cell(cell) => cell.word(word),
        }
    }

    /// `base` as this case's id.
    pub fn id(&self, base: &str) -> String {
        match self {
            CaseRef::Whole(_) => base.to_string(),
            CaseRef::Cell(cell) => cell.id(base),
        }
    }
}

/// `xml` without the elements of every cell but `keep`: elements whose `id` ends `_<other suffix>`, and the references to them in space-separated attributes.
fn isolate_cell(xml: &str, keep: &str) -> String {
    use quick_xml::events::{BytesStart, Event};
    use quick_xml::{Reader, Writer};
    use std::collections::BTreeMap;

    fn id_of(start: &BytesStart<'_>) -> Option<String> {
        start
            .attributes()
            .flatten()
            .find(|a| a.key.as_ref() == b"id")
            .map(|a| String::from_utf8_lossy(&a.value).into_owned())
    }
    // A suffix shared by several ids is a cell's; a lone `_` inside a base id is not.
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut reader = Reader::from_str(xml);
    loop {
        match reader
            .read_event()
            .expect("suite grammar is well-formed XML")
        {
            Event::Start(e) | Event::Empty(e) => {
                if let Some((_, suffix)) = id_of(&e).as_deref().and_then(|id| id.split_once('_')) {
                    *counts.entry(suffix.to_string()).or_default() += 1;
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let others: Vec<String> = counts
        .into_iter()
        .filter(|(suffix, count)| *count >= 4 && suffix != keep)
        .map(|(suffix, _)| suffix)
        .collect();
    let of_other = |name: &str| {
        !name.ends_with(&format!("_{keep}"))
            && others.iter().any(|o| name.ends_with(&format!("_{o}")))
    };

    let droppable = |e: &BytesStart<'_>| {
        id_of(e).is_some_and(|id| of_other(&id))
            && !matches!(e.name().as_ref(), b"CharacterDefinitionTable" | b"Stratum")
    };
    // The element's own text, untouched unless a reference to another cell has to come out of an attribute.
    let tag = |e: &BytesStart<'_>, as_empty: bool, original: &str| -> String {
        let mut changed = false;
        let mut out = BytesStart::new(String::from_utf8_lossy(e.name().as_ref()).into_owned());
        for attr in e.attributes().flatten() {
            let key = String::from_utf8_lossy(attr.key.as_ref()).into_owned();
            let value = String::from_utf8_lossy(&attr.value).into_owned();
            let kept = if key == "id" || key == "characterDefinitionTable" {
                value.clone()
            } else {
                value
                    .split_whitespace()
                    .filter(|token| !of_other(token))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            changed |= kept != value;
            out.push_attribute((key.as_str(), kept.as_str()));
        }
        if !changed {
            return original.to_string();
        }
        let mut writer = Writer::new(Vec::new());
        let event = if as_empty {
            Event::Empty(out)
        } else {
            Event::Start(out)
        };
        writer.write_event(event).unwrap();
        String::from_utf8(writer.into_inner()).unwrap()
    };

    let mut reader = Reader::from_str(xml);
    let mut out = String::new();
    let mut skipping = 0usize;
    loop {
        let from = reader.buffer_position() as usize;
        let event = reader
            .read_event()
            .expect("suite grammar is well-formed XML");
        let to = reader.buffer_position() as usize;
        let original = &xml[from..to];
        match event {
            Event::Eof => break,
            Event::Start(ref e) => {
                if skipping > 0 {
                    skipping += 1;
                } else if droppable(e) {
                    skipping = 1;
                } else {
                    out.push_str(&tag(e, false, original));
                }
            }
            Event::Empty(ref e) => {
                if skipping == 0 && !droppable(e) {
                    out.push_str(&tag(e, true, original));
                }
            }
            Event::End(_) => {
                if skipping > 0 {
                    skipping -= 1;
                } else {
                    out.push_str(original);
                }
            }
            _ => {
                if skipping == 0 {
                    out.push_str(original);
                }
            }
        }
    }
    drop_foreign_templates(drop_symbolless_features(out), &of_other)
}

/// An affix template carries no id, only a name; one named for another cell would still apply to this cell's words with its slots emptied.
fn drop_foreign_templates(mut xml: String, of_other: &dyn Fn(&str) -> bool) -> String {
    let mut from = 0;
    while let Some(start) = xml[from..].find("<AffixTemplate ").map(|i| i + from) {
        let Some(end) = xml[start..]
            .find("</AffixTemplate>")
            .map(|i| i + start + "</AffixTemplate>".len())
        else {
            break;
        };
        let element = &xml[start..end];
        let name = element.find("<Name>").and_then(|open| {
            let rest = &element[open + "<Name>".len()..];
            rest.find("</Name>").map(|close| &rest[..close])
        });
        if name.is_some_and(of_other) {
            xml.replace_range(start..end, "");
            from = start;
        } else {
            from = end;
        }
    }
    xml
}

/// A feature whose every symbol belonged to another cell is gone with them: left empty it would still constrain the cell's segments.
fn drop_symbolless_features(mut xml: String) -> String {
    let mut from = 0;
    while let Some(start) = xml[from..].find("<SymbolicFeature ").map(|i| i + from) {
        let Some(end) = xml[start..]
            .find("</SymbolicFeature>")
            .map(|i| i + start + "</SymbolicFeature>".len())
        else {
            break;
        };
        let element = &xml[start..end];
        let empty = element.find("<Symbols>").is_some_and(|open| {
            let rest = &element[open + "<Symbols>".len()..];
            rest.find("</Symbols>")
                .is_some_and(|close| rest[..close].trim().is_empty())
        });
        if empty {
            xml.replace_range(start..end, "");
            from = start;
        } else {
            from = end;
        }
    }
    xml
}

/// The fixture with this `(category, name)`, panicking — never skipping — when it is absent.
/// Why it fails rather than skips, and why it ignores the claimed scope: docs/design/fixture-pins.md
pub fn require_fixture(category: &str, name: &str) -> FixtureRef {
    let all = discover_scoped(ConformanceScope::All);
    if let Some(found) = all
        .iter()
        .find(|f| f.category == category && f.name == name)
    {
        return found.clone();
    }
    let mut available: Vec<String> = all.iter().map(|f| f.label()).collect();
    available.sort();
    panic!(
        "no conformance fixture `{category}/{name}` exists under either root.\n\n\
         This test names a specific fixture, so an absent one is a failure, not a reason to skip. \
         Either the fixture moved (the v1 -> v2 migration renamed many), the suite retired it \
         (see `conformance/docs/engine-only-fixture-retirement.md`), or it was never carried over \
         and this pin needs a replacement authored against the C# founding oracle.\n\n\
         {} fixture(s) discovered:\n  {}",
        all.len(),
        available.join("\n  ")
    );
}

/// Directory-name prefix of the calibration families in the suite's `calibration/` folder (PanGloss #240).
pub const CALIBRATION_FIXTURE_PREFIX: &str = "cal-";

/// The words of a calibration family are slow on purpose, so its `words.yaml` opens with this phrase, in a comment.
pub const CALIBRATION_ONLY_HEADER: &str = "CALIBRATION ONLY";

/// Whether a `words.yaml` text opens as a calibration file: a leading comment line says `CALIBRATION ONLY` or `kind: calibration`.
pub fn words_yaml_declares_calibration(words_yaml_text: &str) -> bool {
    words_yaml_text
        .lines()
        .map(str::trim)
        .take_while(|line| line.is_empty() || line.starts_with('#'))
        .any(|line| line.contains(CALIBRATION_ONLY_HEADER) || line.contains("kind: calibration"))
}

/// What in `fixtures` is calibration material that fixture enumeration must never return: a `cal-` name, or a `words.yaml` that opens with the CALIBRATION ONLY header.
/// Calibration words can cost 10G each, so a conformance or engine run that reached one would not finish; the check names each offender.
pub fn calibration_leaks(fixtures: &[FixtureRef]) -> Vec<String> {
    let mut leaks = Vec::new();
    for fixture in fixtures {
        if fixture.name.starts_with(CALIBRATION_FIXTURE_PREFIX) {
            leaks.push(format!("{}: name starts with `cal-`", fixture.label()));
        }
        // An unreadable words.yaml is another gate's failure, not a calibration leak.
        if let Ok(text) = std::fs::read_to_string(fixture.words_yaml_path()) {
            if words_yaml_declares_calibration(&text) {
                leaks.push(format!(
                    "{}: words.yaml opens with the {CALIBRATION_ONLY_HEADER} header",
                    fixture.label()
                ));
            }
        }
    }
    leaks
}

/// The "graduation guard": fixture `(category, name)` identities that exist under BOTH roots.
/// Non-empty means a staged fixture has been accepted upstream (its name now also exists under
/// `conformance/`) and the staged copy must be deleted in the same change — see
/// `docs/conformance-staging-plan.md`'s "graduation guard" mechanism.
pub fn graduation_guard_violations(fixtures: &[FixtureRef]) -> Vec<(String, String)> {
    use std::collections::HashSet;
    let machine_keys: HashSet<(String, String)> = fixtures
        .iter()
        .filter(|f| f.root == Root::Machine)
        .map(|f| f.key())
        .collect();
    let mut violations: Vec<(String, String)> = fixtures
        .iter()
        .filter(|f| f.root == Root::Staging && machine_keys.contains(&f.key()))
        .map(|f| f.key())
        .collect();
    violations.sort();
    violations.dedup();
    violations
}

/// True when `staging_md` has an `upstream:` line that is a suite PR URL (number with no leading
/// zero) or `not-producible: row <N> <reason>`, `<N>` naming a row of the suite's cannot-say table
/// (checked as a positive number, not looked up).
pub fn staging_md_has_upstream_line(staging_md: &str) -> bool {
    const PR: &str = "https://github.com/sillsdev/fieldworks-parser-conformance/pull/";
    let positive =
        |n: &str| !n.is_empty() && !n.starts_with('0') && n.chars().all(|c| c.is_ascii_digit());
    staging_md.lines().any(|line| {
        let Some(value) = line.trim().strip_prefix("upstream:") else {
            return false;
        };
        let value = value.trim();
        if let Some(n) = value.strip_prefix(PR) {
            return positive(n);
        }
        let Some(rest) = value.strip_prefix("not-producible:") else {
            return false;
        };
        let mut words = rest.split_whitespace();
        words.next() == Some("row") && words.next().is_some_and(positive) && words.next().is_some()
    })
}

/// Staged fixtures whose STAGING.md lacks a valid `upstream:` line and are not in `baseline`
/// (`category/name` entries), plus baseline entries that now have the line or no longer exist,
/// so the baseline only shrinks. An unreadable STAGING.md (other than absent) is an I/O error.
/// Each result is `(category/name, reason)`.
pub fn staging_upstream_violations(
    fixtures: &[FixtureRef],
    baseline: &std::collections::BTreeSet<String>,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for f in fixtures.iter().filter(|f| f.root == Root::Staging) {
        let id = format!("{}/{}", f.category, f.name);
        let ok = match std::fs::read_to_string(f.staging_md_path()) {
            Ok(s) => staging_md_has_upstream_line(&s),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => {
                out.push((id.clone(), format!("cannot read STAGING.md: {e}")));
                seen.insert(id);
                continue;
            }
        };
        let listed = baseline.contains(&id);
        if !ok && !listed {
            out.push((id.clone(), "missing or invalid upstream: line".to_string()));
        } else if ok && listed {
            out.push((
                id.clone(),
                "now has the line; remove it from the baseline".to_string(),
            ));
        }
        seen.insert(id);
    }
    for id in baseline.difference(&seen) {
        out.push((
            id.clone(),
            "baseline entry has no staged fixture; remove it".to_string(),
        ));
    }
    out.sort();
    out
}

/// Parses the baseline file: one `category/name` per line, `#` comments and blanks ignored.
pub fn parse_upstream_baseline(text: &str) -> std::collections::BTreeSet<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

/// One word on which PanGloss deliberately disagrees with a pinned suite fixture, because the
/// suite's row records a C# defect that a divergence ledger entry describes (for example an
/// `expect_fail` row for a word C# generates but cannot parse). Both sides are the gate's exact
/// rendering, so any change in either fails closed.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PanglossExpectation {
    /// `category/name` of a suite fixture, or `staging:category/name` of a staged one.
    pub fixture: String,
    pub word: String,
    /// The suite row as the gate renders it ([`OracleMismatch::expected`]).
    pub upstream: String,
    /// PanGloss's analyses as the gate renders them ([`OracleMismatch::got`]).
    pub pangloss: String,
    /// The `docs/divergences/` entry, such as `132`.
    pub divergence: String,
    pub note: String,
}

/// `rust/tools/oracle-conformance-known-divergences.json`, which holds both the C# self-check
/// baseline (`divergences`) and PanGloss's own recorded disagreements (`pangloss_expectations`).
pub fn known_divergences_path() -> PathBuf {
    repo_root().join("rust/tools/oracle-conformance-known-divergences.json")
}

/// The `pangloss_expectations` array of the known-divergences file (empty when absent).
pub fn parse_pangloss_expectations(json: &str) -> Result<Vec<PanglossExpectation>, String> {
    #[derive(Deserialize)]
    struct KnownDivergences {
        #[serde(default)]
        pangloss_expectations: Vec<PanglossExpectation>,
    }
    serde_json::from_str::<KnownDivergences>(json)
        .map(|f| f.pangloss_expectations)
        .map_err(|e| format!("known-divergences file: {e}"))
}

/// The index of the expectation that excuses `mismatch` from fixture `fixture_id`. A suite
/// fixture matches an entry keyed `category/name`; a staged fixture matches only an entry keyed
/// `staging:category/name`, and the two never match each other's entries.
pub fn pangloss_expectation_for(
    expectations: &[PanglossExpectation],
    root: Root,
    fixture_id: &str,
    mismatch: &OracleMismatch,
) -> Option<usize> {
    let key = match root {
        Root::Machine => fixture_id.to_string(),
        Root::Staging => format!("staging:{fixture_id}"),
    };
    expectations.iter().position(|e| {
        e.fixture == key
            && e.word == mismatch.word
            && e.upstream == mismatch.expected
            && e.pangloss == mismatch.got
    })
}

/// Expectations that no longer earn their place: one naming no discovered fixture, or one whose
/// pinned fixture was replayed without the recorded mismatch (`used[i]` false), which happens once
/// the suite row is fixed. Each result is `(fixture, word, reason)`.
pub fn pangloss_expectation_violations(
    expectations: &[PanglossExpectation],
    used: &[bool],
    fixtures: &[FixtureRef],
) -> Vec<(String, String, &'static str)> {
    let plain = |f: &FixtureRef| format!("{}/{}", f.category, f.name);
    let staged_key = |f: &FixtureRef| format!("staging:{}", plain(f));
    expectations
        .iter()
        .zip(used)
        .filter_map(|(e, &used)| {
            let keyed = |f: &FixtureRef| match f.root {
                Root::Machine => plain(f) == e.fixture,
                Root::Staging => staged_key(f) == e.fixture,
            };
            let discovered = fixtures.iter().any(|f| plain(f) == e.fixture || keyed(f));
            let pinned = fixtures.iter().any(keyed);
            let reason = if !discovered {
                "names no discovered fixture"
            } else if pinned && !used {
                "the pinned fixture no longer shows this mismatch; delete the entry"
            } else {
                return None;
            };
            Some((e.fixture.clone(), e.word.clone(), reason))
        })
        .collect()
}

/// One `reference-defect` word row of the suite's `status.yaml`: a word the reference gets wrong today, with the answer a fixed reference gives (PROTOCOL.md section 12, `intended`). The owner rule (#725, ADR 0011) grades PanGloss on that answer, not on the reference's row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceDefectRow {
    /// The suite test case, such as `edge-cases/metathesis-swap-then-gap`.
    pub case: String,
    pub word: String,
    /// The `sillsdev/machine` issue or pull request.
    pub reference: String,
    /// The `intended` field as written: `no parse`, or the sorted signatures joined by `; `.
    pub intended: String,
}

impl ReferenceDefectRow {
    /// The `case word` key the gate reports and `PENDING_REFERENCE_DEFECT_ROWS` names.
    pub fn key(&self) -> String {
        format!("{} {}", self.case, self.word)
    }

    /// The intended answer as the comparable multiset a replay produces: empty for `no parse`.
    pub fn intended_multiset(&self) -> Vec<String> {
        intended_multiset(&self.intended)
            .unwrap_or_else(|e| panic!("{}: intended: {e}", self.key()))
    }
}

/// The signature multiset a status.yaml `intended` value names (PROTOCOL.md section 12): `no parse` is the empty multiset, anything else is signatures joined by `; `, repeats kept. Bracketed classes are order-normalized so they compare as sets (section 4).
pub fn intended_multiset(intended: &str) -> Result<Vec<String>, String> {
    if intended == "no parse" {
        return Ok(Vec::new());
    }
    let parts: Vec<&str> = intended.split("; ").collect();
    if let Some(bad) = parts
        .iter()
        .find(|p| p.is_empty() || p.trim() != **p || !p.contains('|') || p.contains(';'))
    {
        return Err(format!(
            "{bad:?} is not `no parse` or signatures joined by \"; \""
        ));
    }
    Ok(comparable_multiset(&parts))
}

/// Every `reference-defect` row from `status.yaml` text. Each is a word row with a well-formed `intended` (ADR 0011); a row without one, or naming a word twice, is an error.
pub fn parse_reference_defect_rows(yaml: &str) -> Result<Vec<ReferenceDefectRow>, String> {
    #[derive(Deserialize)]
    struct Status {
        #[serde(default)]
        exceptions: Vec<Row>,
    }
    #[derive(Deserialize)]
    struct Row {
        case: String,
        #[serde(default)]
        word: Option<String>,
        kind: String,
        #[serde(default, rename = "ref")]
        reference: String,
        #[serde(default)]
        intended: Option<String>,
    }
    let status: Status = serde_yaml::from_str(yaml).map_err(|e| format!("status.yaml: {e}"))?;
    let mut rows: Vec<ReferenceDefectRow> = Vec::new();
    for r in status
        .exceptions
        .into_iter()
        .filter(|r| r.kind == "reference-defect")
    {
        let row = ReferenceDefectRow {
            word: r.word.ok_or_else(|| {
                format!("status.yaml: reference-defect row {} has no word", r.case)
            })?,
            intended: r.intended.ok_or_else(|| {
                format!(
                    "status.yaml: reference-defect row {} has no `intended`",
                    r.case
                )
            })?,
            case: r.case,
            reference: r.reference,
        };
        intended_multiset(&row.intended).map_err(|e| format!("status.yaml: {}: {e}", row.key()))?;
        if rows.iter().any(|o| o.key() == row.key()) {
            return Err(format!("status.yaml: {} appears twice", row.key()));
        }
        rows.push(row);
    }
    Ok(rows)
}

/// The rows of `rows` that name a word of the test case `case`, for replaying it.
pub fn rows_for_case<'a>(
    rows: &'a [ReferenceDefectRow],
    case: &str,
) -> Vec<&'a ReferenceDefectRow> {
    rows.iter().filter(|r| r.case == case).collect()
}

/// The rows (`case word`) of `rows` on replayed test cases that were never graded on `intended`, where `graded[i]` says row `i` was: the word is missing from the fixture's base words, or is skipped or guess-only there, so nothing compared PanGloss with the intended answer.
pub fn ungraded_reference_defect_rows(
    rows: &[ReferenceDefectRow],
    graded: &[bool],
    replayed_cases: &std::collections::BTreeSet<String>,
) -> Vec<String> {
    rows.iter()
        .zip(graded)
        .filter(|(r, g)| !**g && replayed_cases.contains(&r.case))
        .map(|(r, _)| r.key())
        .collect()
}

/// The marker a `docs/divergences/` entry starts a line with to name the suite test cases whose `reference-defect` rows it records, as backticked ids: ``Reference-defect rows: `edge-cases/x`, `edge-cases/y` (sillsdev/machine#649)``.
pub const DIVERGENCE_ROW_MARKER: &str = "Reference-defect rows:";

/// Every `docs/divergences/*.md` file as `(file name, text)`.
pub fn divergence_docs() -> Vec<(String, String)> {
    let dir = repo_root().join("docs/divergences");
    let mut docs: Vec<(String, String)> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|x| x == "md"))
        .map(|e| {
            let text = std::fs::read_to_string(e.path())
                .unwrap_or_else(|err| panic!("{}: {err}", e.path().display()));
            (e.file_name().to_string_lossy().into_owned(), text)
        })
        .collect();
    docs.sort();
    docs
}

/// Where the divergence docs and the suite's `reference-defect` rows disagree: a row whose test case no entry names (a temporary divergence nobody recorded), and a test case an entry names that has no row (the row closed upstream, so the entry's temporary part is done). A row whose key is in `pending` is not yet a divergence (PanGloss still gives the reference's answer), so it needs no entry, though an entry may already name it.
pub fn divergence_doc_row_violations(
    rows: &[ReferenceDefectRow],
    pending: &[&str],
    docs: &[(String, String)],
) -> Vec<String> {
    let mut cited: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for (file, text) in docs {
        for line in text
            .lines()
            .filter(|l| l.starts_with(DIVERGENCE_ROW_MARKER))
        {
            for case in line
                .split('`')
                .skip(1)
                .step_by(2)
                .filter(|c| c.contains('/'))
            {
                cited
                    .entry(case.to_string())
                    .or_default()
                    .push(file.clone());
            }
        }
    }
    let row_cases: std::collections::BTreeSet<&str> =
        rows.iter().map(|r| r.case.as_str()).collect();
    let required: std::collections::BTreeSet<&str> = rows
        .iter()
        .filter(|r| !pending.contains(&r.key().as_str()))
        .map(|r| r.case.as_str())
        .collect();
    let mut violations: Vec<String> = required
        .iter()
        .filter(|c| !cited.contains_key(**c))
        .map(|c| format!("{c}: reference-defect rows, but no docs/divergences entry has a `{DIVERGENCE_ROW_MARKER}` line naming it"))
        .collect();
    violations.extend(
        cited
            .iter()
            .filter(|(c, _)| !row_cases.contains(c.as_str()))
            .map(|(c, files)| format!("{c}: named by {files:?}, but the suite has no reference-defect row for it; the row closed, so remove it from the entry")),
    );
    violations
}

/// The suite's `status.yaml` rows of kind `reference-defect` (empty when the pinned suite has none).
pub fn suite_reference_defect_rows() -> Result<Vec<ReferenceDefectRow>, String> {
    match std::fs::read_to_string(suite_root().join("status.yaml")) {
        Ok(text) => parse_reference_defect_rows(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("status.yaml: {e}")),
    }
}

// Validate nested payloads; tolerate unknown top-level metadata.

#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "WordsYamlWire")]
pub struct WordsYaml {
    pub language: String,
    pub inspired_by: Vec<String>,
    pub sources: Vec<String>,
    pub requires: Vec<String>,
    /// Edge-cases-only: this fixture's founding-oracle run crashed — see `PROTOCOL.md`'s
    /// "expect_crash" section. A generic replay skips such fixtures (there is no signature to
    /// diff — the oracle died before producing one).
    pub expect_crash: bool,
    /// Edge-cases-only: C#'s own `isPathological` gate (`RunnerV2.RunOneSelfCheck`) — excluded
    /// from a default self-check run, exercised only with `--include-pathological`. A generic
    /// replay in this repo's default (<60s) suite skips these the same way.
    pub budget_ms: Option<u64>,
    /// The `morpher:` block (`PROTOCOL.md` section 8); empty when absent, meaning the defaults.
    pub morpher: MorpherSettings,
    pub words: Vec<WordEntry>,
    /// Optional independent settings runs. Each variant carries a complete expected word list.
    pub variants: Vec<SettingsVariant>,
}

/// The `requires` capability a fixture with base or variant `morpher` settings must declare
/// (`PROTOCOL.md` section 5).
pub const MORPHER_SETTINGS_CAPABILITY: &str = "morpher-settings";

/// A fixture's `morpher:` block: `Morpher` host settings its expectations were observed under,
/// keyed by the FieldWorks `<ParserParameters><HC>` element names (`PROTOCOL.md` section 8). `None`
/// means the C# constructor default. Parsing refuses any other key, an empty YAML block, an
/// out-of-range count and a non-boolean flag, because a setting this harness cannot apply must
/// not fall back to the default it was meant to override. The adapter JSON file allows `{}` to
/// represent a materialized default run. `MaxAlternatives` and `MergeMSAs` are deliberately
/// unsupported; neither is mapped to an HC alternative cap or another setting.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MorpherSettings {
    /// `DelReapps` -> `Grammar::deletion_reapplications`.
    pub del_reapps: Option<u32>,
    /// `MaxRoots` (at least 1) -> `Grammar::max_stem_count`.
    pub max_roots: Option<u32>,
    /// `MergeAnalyses` -> `Grammar::merge_equivalent_analyses`.
    pub merge_analyses: Option<bool>,
    /// `MakePartialsFinal` -> `Grammar::always_enforce_final_templates`.
    pub make_partials_final: Option<bool>,
    /// `GuessRoots` -> per-call `ParseOptions::guess_root`; omission keeps adapter-mode guessing off.
    pub guess_roots: Option<bool>,
}

impl MorpherSettings {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Writes every declared value onto `grammar`, where `pg_parse::Morpher::new` reads it.
    pub fn apply_to(&self, grammar: &mut pg_grammar_model::model::Grammar) {
        if let Some(value) = self.del_reapps {
            grammar.deletion_reapplications = value;
        }
        if let Some(value) = self.max_roots {
            grammar.max_stem_count = value;
        }
        if let Some(value) = self.merge_analyses {
            grammar.merge_equivalent_analyses = value;
        }
        if let Some(value) = self.make_partials_final {
            grammar.always_enforce_final_templates = value;
        }
        if let Some(value) = self.guess_roots {
            grammar.guess_roots = value;
        }
    }

    /// Each declared key whose value `morpher` does not run with, as `key: declared X, morpher Y`.
    pub fn unapplied(&self, morpher: &pg_parse::Morpher) -> Vec<String> {
        let mut unapplied = Vec::new();
        let mut check = |key: &str, declared: Option<String>, actual: String| {
            if let Some(declared) = declared {
                if declared != actual {
                    unapplied.push(format!("{key}: declared {declared}, morpher {actual}"));
                }
            }
        };
        check(
            "DelReapps",
            self.del_reapps.map(|v| v.to_string()),
            morpher.deletion_reapplications().to_string(),
        );
        check(
            "MaxRoots",
            self.max_roots.map(|v| v.to_string()),
            morpher.max_stem_count().to_string(),
        );
        check(
            "MergeAnalyses",
            self.merge_analyses.map(|v| v.to_string()),
            morpher.merge_equivalent_analyses().to_string(),
        );
        check(
            "MakePartialsFinal",
            self.make_partials_final.map(|v| v.to_string()),
            morpher.always_enforce_final_templates().to_string(),
        );
        check(
            "GuessRoots",
            self.guess_roots.map(|v| v.to_string()),
            morpher.guess_roots().to_string(),
        );
        unapplied
    }

    /// Parse a JSON object of FieldWorks settings for the standalone adapter. It uses the same
    /// strict key/type/range checks as `words.yaml`; `MergeMSAs` and `MaxAlternatives` remain
    /// deliberately unsupported because this engine has no faithful mapping for them.
    pub fn from_json_str(text: &str) -> Result<Self, String> {
        let json: JsonSettingsMap =
            serde_json::from_str(text).map_err(|e| format!("morpher JSON: {e}"))?;
        let yaml = serde_yaml::to_value(serde_json::Value::Object(json.0))
            .map_err(|e| format!("morpher JSON: {e}"))?;
        Self::from_yaml_value(&yaml, true)
    }

    fn from_yaml(value: &serde_yaml::Value) -> Result<Self, String> {
        Self::from_yaml_value(value, false)
    }

    fn from_yaml_value(value: &serde_yaml::Value, allow_empty: bool) -> Result<Self, String> {
        let serde_yaml::Value::Mapping(map) = value else {
            return Err("morpher: expected a mapping".to_string());
        };
        if map.is_empty() && !allow_empty {
            return Err("morpher: an empty block means the defaults; omit it instead".to_string());
        }
        let mut settings = Self::default();
        for (key, value) in map {
            let Some(key) = key.as_str() else {
                return Err(format!("morpher: keys must be strings, got {key:?}"));
            };
            let count = |minimum: u64| {
                value
                    .as_u64()
                    .filter(|v| *v >= minimum && *v <= i32::MAX as u64)
                    .map(|v| v as u32)
                    .ok_or_else(|| {
                        format!("morpher.{key}: expected a whole number from {minimum} through {}, got {value:?}", i32::MAX)
                    })
            };
            let flag = || {
                value
                    .as_bool()
                    .ok_or_else(|| format!("morpher.{key}: expected true or false, got {value:?}"))
            };
            match key {
                "DelReapps" => settings.del_reapps = Some(count(0)?),
                "MaxRoots" => settings.max_roots = Some(count(1)?),
                "MergeAnalyses" => settings.merge_analyses = Some(flag()?),
                "MakePartialsFinal" => settings.make_partials_final = Some(flag()?),
                "GuessRoots" => settings.guess_roots = Some(flag()?),
                other => {
                    return Err(format!(
                        "morpher: unknown key '{other}' (allowed: DelReapps, MakePartialsFinal, \
                         MaxRoots, MergeAnalyses, GuessRoots; MaxAlternatives and MergeMSAs are \
                         unsupported)"
                    ))
                }
            }
        }
        Ok(settings)
    }
}

/// Duplicate keys make a settings object ambiguous, so preserve them while decoding.
struct JsonSettingsMap(serde_json::Map<String, serde_json::Value>);

impl<'de> Deserialize<'de> for JsonSettingsMap {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct SettingsVisitor;

        impl<'de> serde::de::Visitor<'de> for SettingsVisitor {
            type Value = JsonSettingsMap;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a JSON object containing morpher settings")
            }

            fn visit_map<A>(self, mut access: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let mut object = serde_json::Map::new();
                while let Some((key, value)) = access.next_entry::<String, serde_json::Value>()? {
                    if object.contains_key(&key) {
                        return Err(serde::de::Error::custom(format!(
                            "duplicate setting key {key:?}"
                        )));
                    }
                    object.insert(key, value);
                }
                Ok(JsonSettingsMap(object))
            }
        }

        deserializer.deserialize_map(SettingsVisitor)
    }
}

/// A complete alternate parser run. Settings start from engine defaults; words repeat the base
/// fixture's exact ordered inputs and replace its expected outputs for this run.
#[derive(Debug, Clone)]
pub struct SettingsVariant {
    pub name: String,
    pub morpher: MorpherSettings,
    pub words: Vec<WordEntry>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsVariantWire {
    name: String,
    morpher: Option<serde_yaml::Value>,
    words: Vec<WordEntryWire>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct WordEntryWire {
    word: String,
    #[serde(default, deserialize_with = "deserialize_present")]
    note: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present")]
    provenance: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present")]
    expect_fail: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_present")]
    blocked_by: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_present")]
    neutralizes: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_present")]
    expect_skip: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_present")]
    exercises: Option<Vec<String>>,
    #[serde(default)]
    claims: Vec<ClaimWire>,
    #[serde(default)]
    parses: Vec<ParseEntryWire>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ParseEntryWire {
    signature: String,
    #[serde(default, deserialize_with = "deserialize_present")]
    gloss: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present")]
    rules: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_present")]
    exercises: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_present")]
    guess: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Hash)]
#[serde(deny_unknown_fields)]
struct ClaimWire {
    cell: String,
    #[serde(default, deserialize_with = "deserialize_present")]
    severing: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present")]
    before: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present")]
    after: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present")]
    distinct_from: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present")]
    proof: Option<String>,
}

fn deserialize_present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

impl WordEntryWire {
    fn validate(&self, path: &str, variant: bool, require_metadata: bool) -> Result<(), String> {
        if self.word.is_empty() {
            return Err(format!("{path}.word must be nonempty"));
        }
        if self.note.as_ref().is_some_and(String::is_empty) {
            return Err(format!("{path}.note must be nonempty"));
        }
        if require_metadata && self.note.is_none() {
            return Err(format!("{path}: missing field `note`"));
        }
        validate_unique_strings(&format!("{path}.blocked_by"), self.blocked_by.as_deref())?;
        validate_unique_strings(&format!("{path}.neutralizes"), self.neutralizes.as_deref())?;
        validate_unique_strings(&format!("{path}.exercises"), self.exercises.as_deref())?;

        let expect_fail = self.expect_fail.unwrap_or(false);
        let expect_skip = self.expect_skip.unwrap_or(false);
        if expect_fail && expect_skip {
            return Err(format!(
                "{path} may not set both expect_fail and expect_skip"
            ));
        }
        if (expect_fail || expect_skip) && !self.parses.is_empty() {
            return Err(format!(
                "{path}.parses must be empty when expect_fail or expect_skip is true"
            ));
        }
        if self.blocked_by.is_some() && !expect_fail {
            return Err(format!("{path}.blocked_by requires expect_fail: true"));
        }
        if !expect_fail && !expect_skip && self.parses.is_empty() {
            return Err(format!(
                "{path} requires at least one parse unless expect_fail or expect_skip is true"
            ));
        }

        for (index, parse) in self.parses.iter().enumerate() {
            parse.validate(
                &format!("{path}.parses[{index}]"),
                variant,
                require_metadata,
            )?;
        }

        let mut unique_claims = std::collections::HashSet::new();
        for (index, claim) in self.claims.iter().enumerate() {
            claim.validate(&format!("{path}.claims[{index}]"))?;
            if !unique_claims.insert(claim) {
                return Err(format!("{path}.claims contains a duplicate entry"));
            }
        }

        if variant
            && (self
                .blocked_by
                .as_ref()
                .is_some_and(|values| !values.is_empty())
                || self
                    .neutralizes
                    .as_ref()
                    .is_some_and(|values| !values.is_empty())
                || self
                    .exercises
                    .as_ref()
                    .is_some_and(|values| !values.is_empty())
                || !self.claims.is_empty())
        {
            return Err(format!(
                "{path} may not declare blocked_by, neutralizes, exercises, or claims; variant coverage belongs to the base run"
            ));
        }
        Ok(())
    }

    fn into_entry(self) -> WordEntry {
        WordEntry {
            word: self.word,
            note: self.note,
            provenance: self.provenance,
            expect_fail: self.expect_fail.unwrap_or(false),
            blocked_by: self.blocked_by.unwrap_or_default(),
            neutralizes: self.neutralizes.unwrap_or_default(),
            expect_skip: self.expect_skip.unwrap_or(false),
            exercises: self.exercises.unwrap_or_default(),
            claims: self.claims.into_iter().map(ClaimWire::into_value).collect(),
            parses: self
                .parses
                .into_iter()
                .map(ParseEntryWire::into_entry)
                .collect(),
        }
    }
}

impl ParseEntryWire {
    fn validate(&self, path: &str, variant: bool, require_metadata: bool) -> Result<(), String> {
        if self.signature.is_empty() {
            return Err(format!("{path}.signature must be nonempty"));
        }
        if require_metadata && self.rules.is_none() {
            return Err(format!("{path}: missing field `rules`"));
        }
        if let Some(rules) = &self.rules {
            validate_nonempty_strings(&format!("{path}.rules"), rules)?;
        }
        validate_unique_strings(&format!("{path}.exercises"), self.exercises.as_deref())?;
        if variant
            && self
                .exercises
                .as_ref()
                .is_some_and(|values| !values.is_empty())
        {
            return Err(format!(
                "{path}.exercises must be empty in a settings variant"
            ));
        }
        Ok(())
    }

    fn into_entry(self) -> ParseEntry {
        ParseEntry {
            signature: self.signature,
            gloss: self.gloss,
            rules: self.rules.unwrap_or_default(),
            exercises: self.exercises.unwrap_or_default(),
            guess: self.guess.unwrap_or(false),
        }
    }
}

impl ClaimWire {
    fn validate(&self, path: &str) -> Result<(), String> {
        if self.cell.is_empty() {
            return Err(format!("{path}.cell must be nonempty"));
        }
        for (name, value) in [
            ("severing", self.severing.as_deref()),
            ("before", self.before.as_deref()),
            ("after", self.after.as_deref()),
            ("distinct_from", self.distinct_from.as_deref()),
            ("proof", self.proof.as_deref()),
        ] {
            if value.is_some_and(str::is_empty) {
                return Err(format!("{path}.{name} must be nonempty"));
            }
        }
        let review_bundle = [
            self.severing.is_some(),
            self.before.is_some(),
            self.after.is_some(),
            self.proof.is_some(),
        ];
        if review_bundle.iter().any(|present| *present)
            && review_bundle.iter().any(|present| !present)
        {
            return Err(format!(
                "{path} requires severing, before, after, and proof together"
            ));
        }
        Ok(())
    }

    fn into_value(self) -> serde_yaml::Value {
        let mut map = serde_yaml::Mapping::new();
        let mut insert = |key: &str, value: &str| {
            map.insert(
                serde_yaml::Value::String(key.to_string()),
                serde_yaml::Value::String(value.to_string()),
            );
        };
        insert("cell", &self.cell);
        for (key, value) in [
            ("severing", self.severing),
            ("before", self.before),
            ("after", self.after),
            ("distinct_from", self.distinct_from),
            ("proof", self.proof),
        ] {
            if let Some(value) = value {
                insert(key, &value);
            }
        }
        serde_yaml::Value::Mapping(map)
    }
}

fn validate_nonempty_strings(path: &str, values: &[String]) -> Result<(), String> {
    if let Some(index) = values.iter().position(String::is_empty) {
        return Err(format!("{path}[{index}] must be nonempty"));
    }
    Ok(())
}

fn validate_unique_strings(path: &str, values: Option<&[String]>) -> Result<(), String> {
    if let Some(values) = values {
        validate_nonempty_strings(path, values)?;
        let mut unique = std::collections::HashSet::new();
        if values.iter().any(|value| !unique.insert(value)) {
            return Err(format!("{path} contains a duplicate entry"));
        }
    }
    Ok(())
}

/// Raw front matter, resolved into [`WordsYaml`] by `TryFrom` below.
#[derive(Debug, Clone, Deserialize)]
struct WordsYamlWire {
    language: String,
    #[serde(default)]
    inspired_by: Vec<String>,
    #[serde(default)]
    sources: Vec<String>,
    #[serde(default)]
    requires: Vec<String>,
    #[serde(default)]
    expect_crash: bool,
    #[serde(default, deserialize_with = "deserialize_present")]
    budget_ms: Option<u64>,
    #[serde(default, deserialize_with = "deserialize_present")]
    morpher: Option<serde_yaml::Value>,
    words: Vec<WordEntryWire>,
    #[serde(default, deserialize_with = "deserialize_present")]
    generated_no_parse: Option<Vec<GeneratedNoParseWire>>,
    #[serde(default, deserialize_with = "deserialize_present")]
    variants: Option<Vec<SettingsVariantWire>>,
}

/// One `generated_no_parse` rule (`PROTOCOL.md` section 13).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct GeneratedNoParseWire {
    alphabet: Vec<String>,
    #[serde(default)]
    min_length: Option<usize>,
    max_length: usize,
    note: String,
    exercises: Vec<String>,
}

/// The most words one rule may span, counted before listed words are removed (`PROTOCOL.md` section 13).
const MAX_GENERATED_SPACE: u64 = 100_000;

impl GeneratedNoParseWire {
    fn min_length(&self) -> usize {
        self.min_length.unwrap_or(1)
    }

    fn validate(&self, path: &str) -> Result<(), String> {
        validate_nonempty_strings(&format!("{path}.alphabet"), &self.alphabet)?;
        validate_unique_strings(&format!("{path}.alphabet"), Some(&self.alphabet))?;
        if self.alphabet.is_empty() {
            return Err(format!("{path}.alphabet must be nonempty"));
        }
        if self.min_length() < 1 || self.min_length() > self.max_length {
            return Err(format!(
                "{path}: need 1 <= min_length <= max_length (got {} and {})",
                self.min_length(),
                self.max_length
            ));
        }
        if self.note.is_empty() {
            return Err(format!("{path}.note must be nonempty"));
        }
        if self.exercises.is_empty() {
            return Err(format!("{path}.exercises must list at least one label"));
        }
        validate_nonempty_strings(&format!("{path}.exercises"), &self.exercises)?;
        let mut space = 0u64;
        for length in self.min_length()..=self.max_length {
            let count = (self.alphabet.len() as u64)
                .checked_pow(length as u32)
                .unwrap_or(u64::MAX);
            space = space.saturating_add(count);
        }
        if space > MAX_GENERATED_SPACE {
            return Err(format!(
                "{path} spans more than {MAX_GENERATED_SPACE} words"
            ));
        }
        Ok(())
    }

    /// Appends this rule's unseen words in `PROTOCOL.md` section 13 order.
    fn expand_into(
        &self,
        words: &mut Vec<WordEntry>,
        seen: &mut std::collections::HashSet<String>,
    ) {
        for length in self.min_length()..=self.max_length {
            let mut indices = vec![0usize; length];
            loop {
                let text: String = indices.iter().map(|&i| self.alphabet[i].as_str()).collect();
                if seen.insert(text.clone()) {
                    words.push(WordEntry {
                        word: text,
                        note: Some(self.note.clone()),
                        provenance: None,
                        expect_fail: true,
                        blocked_by: Vec::new(),
                        neutralizes: Vec::new(),
                        expect_skip: false,
                        exercises: self.exercises.clone(),
                        claims: Vec::new(),
                        parses: Vec::new(),
                    });
                }
                // Odometer: the last position varies fastest.
                let mut position = length;
                let mut exhausted = true;
                while position > 0 {
                    position -= 1;
                    indices[position] += 1;
                    if indices[position] < self.alphabet.len() {
                        exhausted = false;
                        break;
                    }
                    indices[position] = 0;
                }
                if exhausted {
                    break;
                }
            }
        }
    }
}

impl TryFrom<WordsYamlWire> for WordsYaml {
    type Error = String;

    fn try_from(wire: WordsYamlWire) -> Result<Self, Self::Error> {
        if wire.language.is_empty() {
            return Err("language must be nonempty".to_string());
        }
        validate_nonempty_strings("inspired_by", &wire.inspired_by)?;
        validate_nonempty_strings("sources", &wire.sources)?;
        validate_unique_strings("requires", Some(&wire.requires))?;
        if wire.words.is_empty() {
            return Err("words must contain at least one entry".to_string());
        }
        for (index, word) in wire.words.iter().enumerate() {
            word.validate(&format!("words[{index}]"), false, wire.variants.is_some())?;
        }
        let generated_rules = wire.generated_no_parse.unwrap_or_default();
        for (index, rule) in generated_rules.iter().enumerate() {
            rule.validate(&format!("generated_no_parse[{index}]"))?;
        }
        if wire.budget_ms == Some(0) {
            return Err("budget_ms must be at least 1".to_string());
        }
        let morpher = match &wire.morpher {
            None => MorpherSettings::default(),
            Some(value) => MorpherSettings::from_yaml(value)?,
        };
        let base_inputs: Vec<String> = wire.words.iter().map(|word| word.word.clone()).collect();
        let mut names = std::collections::HashSet::new();
        let (variants_present, variant_wires) = match wire.variants {
            None => (false, Vec::new()),
            Some(variants) if variants.is_empty() => {
                return Err("variants must contain at least one entry when present".to_string())
            }
            Some(variants) => (true, variants),
        };
        let mut variants = Vec::with_capacity(variant_wires.len());
        for variant in variant_wires {
            validate_variant_name(&variant.name)?;
            if variant.name == "default" {
                return Err("variants: name 'default' is reserved for the base run".to_string());
            }
            if !names.insert(variant.name.clone()) {
                return Err(format!("variants: duplicate name {:?}", variant.name));
            }
            let variant_morpher = variant.morpher.as_ref().ok_or_else(|| {
                format!(
                    "variants.{}.morpher: a nonempty settings mapping is required",
                    variant.name
                )
            })?;
            let variant_morpher = MorpherSettings::from_yaml(variant_morpher)
                .map_err(|error| format!("variants.{}.{}", variant.name, error))?;
            if variant.words.is_empty() {
                return Err(format!(
                    "variants.{}.words must contain at least one entry",
                    variant.name
                ));
            }
            for (index, word) in variant.words.iter().enumerate() {
                word.validate(
                    &format!("variants.{}.words[{index}]", variant.name),
                    true,
                    true,
                )?;
            }
            let variant_inputs: Vec<String> =
                variant.words.iter().map(|word| word.word.clone()).collect();
            if variant_inputs != base_inputs {
                return Err(format!(
                    "variants.{}.words must contain the exact same ordered word inputs as base words",
                    variant.name
                ));
            }
            variants.push(SettingsVariant {
                name: variant.name,
                morpher: variant_morpher,
                words: variant
                    .words
                    .into_iter()
                    .map(WordEntryWire::into_entry)
                    .collect(),
            });
        }
        let mut words: Vec<WordEntry> = wire
            .words
            .into_iter()
            .map(WordEntryWire::into_entry)
            .collect();
        let mut seen: std::collections::HashSet<String> =
            words.iter().map(|word| word.word.clone()).collect();
        for rule in &generated_rules {
            rule.expand_into(&mut words, &mut seen);
        }
        let requires_settings = wire
            .requires
            .iter()
            .any(|r| r == MORPHER_SETTINGS_CAPABILITY);
        let settings_present = !morpher.is_empty() || variants_present;
        if requires_settings != settings_present {
            return Err(format!(
                "requires lists {MORPHER_SETTINGS_CAPABILITY} exactly when base or variant \
                 morpher settings are present (requires {:?}, settings {})",
                wire.requires,
                if settings_present {
                    "present"
                } else {
                    "absent"
                }
            ));
        }
        Ok(WordsYaml {
            language: wire.language,
            inspired_by: wire.inspired_by,
            sources: wire.sources,
            requires: wire.requires,
            expect_crash: wire.expect_crash,
            budget_ms: wire.budget_ms,
            morpher,
            words,
            variants,
        })
    }
}

fn validate_variant_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err(format!(
            "variants: invalid name {name:?}; expected nonempty lowercase [a-z0-9-]+"
        ));
    }
    Ok(())
}

impl WordsYaml {
    /// Parse `words.yaml` text that is not on disk as a fixture, such as a suite row set under review.
    pub fn from_yaml_str(text: &str) -> Result<Self, String> {
        serde_yaml::from_str(text).map_err(|e| format!("parse words.yaml: {e}"))
    }

    /// Copy the fixture metadata into an independent run using one variant's settings and answers.
    pub fn for_variant(&self, variant: &SettingsVariant) -> Self {
        Self {
            language: self.language.clone(),
            inspired_by: self.inspired_by.clone(),
            sources: self.sources.clone(),
            requires: self.requires.clone(),
            expect_crash: self.expect_crash,
            budget_ms: self.budget_ms,
            morpher: variant.morpher.clone(),
            words: variant.words.clone(),
            variants: Vec::new(),
        }
    }

    /// Reason to skip this fixture entirely in a generic, always-on replay test — `None` means
    /// "replay it". See the field docs above for why `expect_crash`/`budget_ms` are excluded.
    pub fn skip_in_generic_replay(&self) -> Option<&'static str> {
        if self.expect_crash {
            return Some("expect_crash fixture (no signature ground truth to diff against)");
        }
        if self.budget_ms.is_some() {
            return Some(
                "budget_ms/pathological fixture (opt-in only, mirrors C#'s isPathological gate)",
            );
        }
        None
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct WordEntry {
    pub word: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub provenance: Option<String>,
    /// Well-formed input, zero valid analyses (the oracle's `-` signature).
    #[serde(default)]
    pub expect_fail: bool,
    #[serde(default)]
    pub blocked_by: Vec<String>,
    #[serde(default)]
    pub neutralizes: Vec<String>,
    /// The oracle throws `InvalidShapeException` — batch status `SKIPPED`, not `ok`.
    #[serde(default)]
    pub expect_skip: bool,
    #[serde(default)]
    pub exercises: Vec<String>,
    #[serde(default)]
    pub claims: Vec<serde_yaml::Value>,
    #[serde(default)]
    pub parses: Vec<ParseEntry>,
}

impl WordEntry {
    /// `PROTOCOL.md` section 3's legacy adapter-mode omission rule. A generic run without an
    /// explicit `GuessRoots` value skips words carrying any `guess: true` parse.
    pub fn adapter_visible(&self) -> bool {
        self.adapter_visible_for_guess_roots(false)
    }

    /// Variant-aware visibility: an explicitly supplied GuessRoots setting makes guessed words
    /// part of that run's complete expected word list, whether the value is true or false.
    pub fn adapter_visible_for_guess_roots(&self, guess_roots_explicit: bool) -> bool {
        guess_roots_explicit || !self.parses.iter().any(|p| p.guess)
    }

    /// The `PROTOCOL.md` section 2/3 expected `signature` column for this word: `-` if the word
    /// has no (adapter-visible) parses, else the ordinally-sorted, `;`-joined set of declared
    /// `parses[].signature` values — the same algorithm `pg_parse::ParseOutcome::signature`
    /// implements for the engine's actual output, so the two are directly comparable.
    pub fn expected_signature(&self) -> String {
        if self.parses.is_empty() {
            return "-".to_string();
        }
        self.expected_multiset().join(";")
    }

    /// The sorted, non-deduped multiset `expected_signature` joins — declared parses are never
    /// deduped (two `parses` entries with the identical `signature` string, e.g.
    /// `edge-cases/mpr-gated-exception`'s `mentanukam`, mean the oracle really produced two
    /// analyses, per `PROTOCOL.md` section 4 rule 3), so exposing this separately lets a caller
    /// compare COUNTS, not just the joined string.
    pub fn expected_multiset(&self) -> Vec<String> {
        let mut sigs: Vec<String> = self.parses.iter().map(|p| p.signature.clone()).collect();
        sigs.sort();
        sigs
    }
}

/// The members of a class body: one character, or a parenthesized multi-character segment such as `(ch)`, which stays whole (PROTOCOL.md section 12).
fn class_members(body: &str) -> Vec<String> {
    let mut units = Vec::new();
    let mut rest = body;
    while let Some(c) = rest.chars().next() {
        let len = match (c, rest.find(')')) {
            ('(', Some(close)) => close + 1,
            _ => c.len_utf8(),
        };
        units.push(rest[..len].to_string());
        rest = &rest[len..];
    }
    units
}

/// Sorts the members of every bracketed class (`[ea]` -> `[ae]`, `[^ea]` -> `[^ae]`) in a signature
/// entry. HermitCrab renders class members in character-table insertion order, which FieldWorks
/// fills from an unordered collection, so member order is not part of the shape
/// (sillsdev/machine#573).
pub fn normalize_class_order(signature: &str) -> String {
    let mut out = String::with_capacity(signature.len());
    let mut rest = signature;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        let Some(close) = after.find(']') else { break };
        let inner = &after[..close];
        if inner.contains('[') {
            out.push_str(&rest[..=open]);
            rest = after;
            continue;
        }
        let (negation, members) = match inner.strip_prefix('^') {
            Some(members) => ("^", members),
            None => ("", inner),
        };
        let mut units = class_members(members);
        units.sort_unstable();
        out.push_str(&rest[..=open]);
        out.push_str(negation);
        out.extend(units);
        out.push(']');
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// The signature entries with bracketed classes order-normalized, sorted and not deduped: the form
/// two signature multisets are compared in.
pub fn comparable_multiset<S: AsRef<str>>(entries: &[S]) -> Vec<String> {
    let mut sigs: Vec<String> = entries
        .iter()
        .map(|e| normalize_class_order(e.as_ref()))
        .collect();
    sigs.sort();
    sigs
}

/// Whether two joined signatures (`-` or `;`-joined entries) are equal as multisets with
/// bracketed classes compared as sets.
pub fn signatures_equal(left: &str, right: &str) -> bool {
    let split = |s: &str| -> Vec<String> {
        if s == "-" {
            Vec::new()
        } else {
            comparable_multiset(&s.split(';').collect::<Vec<_>>())
        }
    };
    split(left) == split(right)
}

#[derive(Debug, Clone, Deserialize)]
pub struct ParseEntry {
    pub signature: String,
    #[serde(default)]
    pub gloss: Option<String>,
    #[serde(default)]
    pub rules: Vec<String>,
    #[serde(default)]
    pub exercises: Vec<String>,
    /// A `Guesser`/`LexicalGuess` analysis (`PROTOCOL.md` section 3) — omitted by legacy adapter
    /// runs, but included when that run explicitly supplies `GuessRoots`.
    #[serde(default)]
    pub guess: bool,
}

// Oracle replay: drives pg_parse::Morpher (this repo's own full engine) as the adapter — pangloss IS the oracle for anything authored/verified against it, rather than the C# founding oracle.

/// Replay every adapter-visible word in `words_yaml` against `morpher`, asserting the
/// `PROTOCOL.md` status+signature match (`expect_skip` -> `invalid_shape`, else the sorted-joined
/// signature). Panics (via `assert_eq!`/`assert!`) on the first mismatch, naming `fixture_label`.
/// Returns the number of words actually checked, so callers can additionally assert that count
/// against an expected total (catches a fixture silently shrinking to zero checked words).
pub fn assert_matches_oracle(
    fixture_label: &str,
    words_yaml: &WordsYaml,
    morpher: &pg_parse::Morpher,
) -> usize {
    let replay = replay_against_oracle(words_yaml, morpher);
    if let Some(m) = replay.mismatches.first() {
        panic!(
            "{fixture_label}: word {:?} {}\n  left (HC-Rust): {:?}\n right (oracle):  {:?}",
            m.word, m.what, m.got, m.expected
        );
    }
    replay.checked
}

/// One word where HC-Rust and the committed oracle expectation disagree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OracleMismatch {
    pub word: String,
    pub what: &'static str,
    pub got: String,
    pub expected: String,
}

/// The outcome of replaying every adapter-visible word: how many were compared, and every disagreement.
#[derive(Debug, Default)]
pub struct OracleReplay {
    pub checked: usize,
    pub mismatches: Vec<OracleMismatch>,
    /// Words compared with a `reference-defect` row's `intended` answer instead of the fixture's expected rows.
    pub graded: Vec<String>,
}

/// One independently evaluated run for a fixture. `is_base` marks the only run included in the
/// fixture coverage total; named settings variants are replayed without changing fixture coverage.
#[derive(Debug)]
pub struct NamedOracleReplay {
    pub name: String,
    pub is_base: bool,
    pub replay: OracleReplay,
}

/// Replay the base run and every declared settings variant. Each grammar is freshly loaded from
/// `grammar.xml`; the variant does not inherit the base run's `morpher:` settings.
///
/// `rows` are the suite's `reference-defect` rows for this test case; the base run grades each of their words on `intended` (the variants never do: a variant's settings can change a word's answer).
pub fn replay_fixture_runs(
    fixture: &FixtureRef,
    words_yaml: &WordsYaml,
    rows: &[&ReferenceDefectRow],
) -> Vec<NamedOracleReplay> {
    let mut runs = Vec::with_capacity(1 + words_yaml.variants.len());
    let run = |name: String, words: &WordsYaml, is_base: bool| {
        let grammar = std::sync::Arc::new(fixture.load_grammar_with_settings(&words.morpher));
        let morpher = pg_parse::Morpher::new(grammar.clone(), usize::MAX);
        let mut replay =
            replay_against_oracle_graded(words, &morpher, if is_base { rows } else { &[] });
        if replay.checked == 0 {
            replay.mismatches.push(OracleMismatch {
                word: "<run>".to_string(),
                what: "run compared no adapter-visible words",
                got: "0 comparisons".to_string(),
                expected: "at least one comparison; declare GuessRoots to include guessed words"
                    .to_string(),
            });
        }
        NamedOracleReplay {
            name,
            is_base,
            replay,
        }
    };

    runs.push(run(fixture.label(), words_yaml, true));
    for variant in &words_yaml.variants {
        let variant_words = words_yaml.for_variant(variant);
        runs.push(run(
            format!("{}#variant={}", fixture.label(), variant.name),
            &variant_words,
            false,
        ));
    }
    runs
}

/// The non-panicking core of `assert_matches_oracle`: replays every adapter-visible word and collects
/// each disagreement instead of stopping at the first, so a gate can compare the whole set against a
/// declared known-divergence list and fail on a divergence that is missing as well as one that is new.
///
/// The signature check compares the produced and declared analyses as **multisets**, not as the
/// joined signature string: two `parses` entries (or two produced analyses) with the identical
/// rendered signature are two distinct analyses, not one repeated twice —
/// `conformance/PROTOCOL.md` section 4 rule 3 ("a genuine difference ... in how many times
/// a given entry appears IS a failure"), witnessed by `edge-cases/mpr-gated-exception`'s
/// `mentanukam` and `edge-cases/head-ambiguous-compounding`'s `dakimo`. `pg_parse::result_multiset`
/// and [`WordEntry::expected_multiset`] are the same sort-without-dedup each side's `signature()`
/// already joins, called directly here rather than reparsed out of the joined string, so this
/// cannot drift from what `signature()`/`expected_signature()` report.
pub fn replay_against_oracle(words_yaml: &WordsYaml, morpher: &pg_parse::Morpher) -> OracleReplay {
    replay_against_oracle_graded(words_yaml, morpher, &[])
}

/// [`replay_against_oracle`] with the suite's `reference-defect` rows applied: a word a row names is compared with the row's `intended` multiset (`no parse` is the empty one), not with the fixture's expected rows, and is listed in [`OracleReplay::graded`] (ADR 0011). A graded word the engine answers as the reference does is a mismatch like any other.
pub fn replay_against_oracle_graded(
    words_yaml: &WordsYaml,
    morpher: &pg_parse::Morpher,
    rows: &[&ReferenceDefectRow],
) -> OracleReplay {
    let mut replay = OracleReplay::default();
    for unapplied in words_yaml.morpher.unapplied(morpher) {
        replay.mismatches.push(OracleMismatch {
            word: "<morpher:>".to_string(),
            what:
                "the fixture's morpher: setting is not applied to this Morpher (build its grammar \
                   with FixtureRef::load_grammar)",
            got: unapplied,
            expected: format!("{:?}", words_yaml.morpher),
        });
    }
    let parse_options = pg_parse::ParseOptions::default()
        .with_guess_root(words_yaml.morpher.guess_roots.unwrap_or(false));
    for w in &words_yaml.words {
        if !w.adapter_visible_for_guess_roots(words_yaml.morpher.guess_roots.is_some()) {
            continue; // self-check-only (guess:true parse), PROTOCOL.md section 3
        }
        let outcome = morpher.parse_word_opts(&w.word, &parse_options);
        replay.checked += 1;
        if outcome.capped || outcome.timed_out {
            replay.mismatches.push(OracleMismatch {
                word: w.word.clone(),
                what: "incomplete parse cannot satisfy an oracle expectation",
                got: format!("capped={}, timed_out={}", outcome.capped, outcome.timed_out),
                expected: "complete parse".to_string(),
            });
            continue;
        }
        if w.expect_skip {
            if !outcome.invalid_shape {
                replay.mismatches.push(OracleMismatch {
                    word: w.word.clone(),
                    what: "expected SKIPPED (invalid shape) but engine produced a result",
                    got: outcome.signature(),
                    expected: "<skipped>".to_string(),
                });
            }
            continue;
        }
        if outcome.invalid_shape {
            replay.mismatches.push(OracleMismatch {
                word: w.word.clone(),
                what: "unexpectedly SKIPPED (invalid shape)",
                got: "<skipped>".to_string(),
                expected: w.expected_signature(),
            });
            continue;
        }
        // See this function's doc comment: multiset, not joined-string, comparison.
        let got_multiset = comparable_multiset(&pg_parse::result_multiset(&outcome.analyses));
        let defect: Option<&&ReferenceDefectRow> = rows.iter().find(|r| r.word == w.word);
        if defect.is_some() {
            replay.graded.push(w.word.clone());
        }
        let expected_multiset = match defect {
            Some(row) => row.intended_multiset(),
            None => comparable_multiset(&w.expected_multiset()),
        };
        if got_multiset != expected_multiset {
            replay.mismatches.push(OracleMismatch {
                word: w.word.clone(),
                what: if defect.is_some() {
                    "analysis multiset mismatch vs the status.yaml `intended` answer of a \
                     reference-defect row (HC-Rust must give the fixed answer, not the reference's)"
                } else {
                    "analysis multiset mismatch vs oracle (HC-Rust must reproduce the oracle's \
                     exact derivation count per entry, not only its set of distinct analyses)"
                },
                got: format!("{got_multiset:?}"),
                expected: format!("{expected_multiset:?}"),
            });
        }
    }
    replay
}

/// Render PanGloss results in the Machine adapter's canonical five-column TSV form. The settings
/// file is a direct JSON mapping of supported FieldWorks morpher settings; unsupported settings
/// such as `MergeMSAs` and `MaxAlternatives` are refused instead of silently ignored.
pub fn render_adapter_tsv(
    grammar_xml: &str,
    words_text: &str,
    morpher_json: &str,
) -> Result<String, String> {
    let settings = MorpherSettings::from_json_str(morpher_json)?;
    let mut grammar = pg_grammar::load(grammar_xml).map_err(|e| format!("grammar: {e}"))?;
    settings.apply_to(&mut grammar);
    let grammar = std::sync::Arc::new(grammar);
    let morpher = pg_parse::Morpher::new(grammar.clone(), usize::MAX);
    let options =
        pg_parse::ParseOptions::default().with_guess_root(settings.guess_roots.unwrap_or(false));

    let mut output = String::new();
    for (index, word) in words_text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .enumerate()
    {
        if word.contains('\t') {
            return Err(format!(
                "word at adapter row {index} contains a tab and cannot be represented in TSV"
            ));
        }
        let started = std::time::Instant::now();
        let outcome = morpher.parse_word_opts(word, &options);
        let elapsed_ms = started.elapsed().as_millis();
        if outcome.capped || outcome.timed_out {
            return Err(format!(
                "incomplete parse at adapter row {index} ({word:?}): capped={}, timed_out={}",
                outcome.capped, outcome.timed_out
            ));
        }
        let (status, signature) = if outcome.invalid_shape {
            ("SKIPPED", "-".to_string())
        } else {
            ("ok", outcome.signature())
        };
        output.push_str(&format!(
            "{index}\t{word}\t{elapsed_ms}\t{status}\t{signature}\n"
        ));
    }
    Ok(output)
}

#[cfg(test)]
mod tests;
