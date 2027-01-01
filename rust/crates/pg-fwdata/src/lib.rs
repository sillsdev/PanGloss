//! `pg-fwdata` imports FieldWorks `.fwdata` project files and `.fwbackup` archives into
//! `pg_snapshot::Snapshot` values. Vernacular exemplar characters come from
//! `WritingSystemStore/*.ldml`: a backup's own embedded copy, or -- for a plain `.fwdata` --
//! a sibling `WritingSystemStore/` directory next to it on disk; a missing default vernacular LDML warns.
//!
//! # Two layers, one crate
//!
//! 1. **Parser** (`xml`/`node`): a streaming `quick_xml` reader (`.fwdata` is a flat sequence
//!    of `<rt class="..." guid="..." [ownerguid="..."]>` records; Sena 3 is ~54MB, so this never
//!    builds a DOM of the whole document — only records whose class the extractor needs are
//!    parsed into a small per-record `node::Node` tree at all; everything else is skipped
//!    without being parsed).
//! 2. **Extractor** (`extract`): object graph → `pg_snapshot::Snapshot`, one function per
//!    snapshot section.
//!
//! # Robustness
//!
//! This crate tolerates stale or dangling data in otherwise-valid projects: dangling `objsur`
//! targets, unrecognized morph-type GUIDs, and missing expected fields become warnings in the
//! returned `ImportReport`. Hard errors cover I/O failures, invalid XML, non-`.fwdata` input,
//! malformed parser-source metadata, and malformed entry exclusion flags that cannot be represented safely.
//! Backup archive structure and member-access failures are reported separately as `Backup`.
#![forbid(unsafe_code)]

mod extract;
mod fwbackup;
pub mod guide;
mod morphtype;
mod node;
mod parser_params;
mod writing_system;
mod xml;

pub use xml::FwdataRtObserver;

use std::collections::BTreeMap;
use std::path::Path;

use pg_snapshot::{FwClass, FwObjectRef, InventoryDelta, Snapshot, Warning};
use thiserror::Error;

/// Hard errors from `import_file`: I/O failures, invalid XML or non-`.fwdata` input, and source
/// metadata whose parser selector or entry exclusion flag is malformed or unsupported. Data quality issues within an
/// otherwise-valid project become `ImportReport` warnings. `Backup` covers malformed ZIP
/// structure, member lookup, and LDML/member access failures; parsing the embedded `.fwdata` can
/// instead return `Xml`, `NotFwdata`, or `InvalidSource`.
#[derive(Debug, Error)]
pub enum ImportError {
    #[error("failed to read {0}")]
    Io(#[source] std::io::Error),
    #[error("malformed XML: {0}")]
    Xml(String),
    #[error("not a .fwdata file: no <rt> records found")]
    NotFwdata,
    #[error("not a .fwbackup: {0}")]
    Backup(String),
    #[error("{code}: {message}")]
    InvalidSource {
        code: pg_snapshot::ImportWarningCode,
        message: String,
    },
}

/// Everything worth telling a caller about how the import went, beyond the `Snapshot` itself.
/// Nonfatal warnings do not fail the import; fatal source issues are recorded in the returned
/// `Snapshot`'s `conversion_provenance` and callers must refuse to publish that snapshot. Each
/// warning carries a stable short code alongside its prose for assessment report comparison.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ImportReport {
    pub warnings: Vec<Warning>,
    /// Analyses retained in FieldWorks wordforms; grammar compilation does not consume them.
    pub stored_analyses: Vec<StoredAnalysis>,
    /// The wordforms a person marked correct or incorrect; see [`WordformSpelling`].
    pub wordform_spellings: WordformSpellings,
    /// Human-approved `WfiGloss` forms keyed by wordform surface form; carried into compiled
    /// snapshots/catalogs only when opted in.
    pub wfi_glosses: BTreeMap<String, Vec<String>>,
}

/// What a person decided about a wordform's spelling in FieldWorks; a wordform left undecided is not listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpellingStatus {
    Correct,
    Incorrect,
}

/// The marks of a project and the guid of its `LangProject`, which a marks document names as its provenance. Reads as the slice of marks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WordformSpellings {
    /// The `LangProject` guid; absent when the project has no language project record.
    pub project_guid: Option<String>,
    pub marks: Vec<WordformSpelling>,
}

impl std::ops::Deref for WordformSpellings {
    type Target = [WordformSpelling];
    fn deref(&self) -> &[WordformSpelling] {
        &self.marks
    }
}

/// One FieldWorks wordform with a decided `SpellingStatus`, by its form in the default vernacular writing system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordformSpelling {
    pub form: String,
    pub status: SpellingStatus,
}

/// One FieldWorks `WfiAnalysis` attached to a wordform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredAnalysis {
    pub wordform_guid: String,
    pub wordform: Option<String>,
    pub analysis_guid: String,
    pub morphs: Vec<StoredAnalysisMorph>,
    pub issue: Option<String>,
}

/// The FieldWorks stored-analysis key and its display form for one morph bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredAnalysisMorph {
    pub allomorph_guid: Option<String>,
    pub msa_guid: Option<String>,
    pub inflection_type_guid: Option<String>,
    pub form: Option<String>,
}

/// Controls which FieldWorks records and provenance tables an import retains and extracts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportOptions {
    pub lean: bool,
    pub include_stored_analyses: bool,
    pub include_wfi_glosses: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            lean: false,
            include_stored_analyses: true,
            include_wfi_glosses: true,
        }
    }
}

/// Import a `.fwdata` project file or `.fwbackup` archive into a `Snapshot` plus an `ImportReport`
/// of anything tolerated along the way. Vernacular exemplar characters come from
/// `WritingSystemStore/*.ldml` -- a backup's embedded copy, or a plain `.fwdata`'s sibling
/// directory on disk; when the default vernacular LDML is absent, `exemplar_characters` stays empty and a warning is emitted.
/// For a direct `.fwdata` import, the input file stem becomes `project.name`; for a `.fwbackup`
/// import, the embedded top-level `.fwdata` entry stem becomes `project.name`.
pub fn import_file(path: &Path) -> Result<(Snapshot, ImportReport), ImportError> {
    import_file_with(path, ImportOptions::default(), None)
}

/// As `import_file`, applying `options` to skip unneeded record classes and provenance tables.
pub fn import_file_with_options(
    path: &Path,
    options: ImportOptions,
) -> Result<(Snapshot, ImportReport), ImportError> {
    import_file_with(path, options, None)
}

/// As `import_file`, but the snapshot's provenance keeps its census, source objects and issues and omits the import-stage inventory sets and load decisions, which only the facts export reads. Compiling a grammar needs nothing more, and skipping them cuts the import's peak heap by about a fifth on a large project.
pub fn import_file_lean(path: &Path) -> Result<(Snapshot, ImportReport), ImportError> {
    import_file_with(
        path,
        ImportOptions {
            lean: true,
            ..ImportOptions::default()
        },
        None,
    )
}

/// As `import_file_lean`, while streaming `<rt>` record events to `observer` so a single pass can serve another consumer.
pub fn import_file_lean_observing(
    path: &Path,
    observer: &mut dyn FwdataRtObserver,
) -> Result<(Snapshot, ImportReport), ImportError> {
    import_file_with(
        path,
        ImportOptions {
            lean: true,
            ..ImportOptions::default()
        },
        Some(observer),
    )
}

/// As `import_file_with_options`, while streaming every `<rt>` record event (including records skipped from `RawGraph` retention) to `observer`.
pub fn import_file_with_options_observing(
    path: &Path,
    options: ImportOptions,
    observer: &mut dyn FwdataRtObserver,
) -> Result<(Snapshot, ImportReport), ImportError> {
    import_file_with(path, options, Some(observer))
}

fn import_file_with(
    path: &Path,
    options: ImportOptions,
    observer: Option<&mut dyn FwdataRtObserver>,
) -> Result<(Snapshot, ImportReport), ImportError> {
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("fwbackup"))
    {
        return fwbackup::import_fwbackup_with_observer(path, options, observer);
    }
    let graph = xml::parse_fwdata_with_observer(
        path,
        observer,
        options.include_stored_analyses,
        options.include_wfi_glosses,
    )?;
    let filename_stem = file_stem(path);
    let (mut snapshot, mut warnings) = if options.lean {
        extract::extract_lean(&graph, &filename_stem)?
    } else {
        extract::extract(&graph, &filename_stem)?
    };
    let stored_analyses = if options.include_stored_analyses {
        extract::stored_analyses(&graph, &snapshot.project.vernacular_writing_systems)
    } else {
        Vec::new()
    };
    let (wordform_spellings, spelling_warnings) =
        extract::wordform_spellings(&graph, &snapshot.project.vernacular_writing_systems);
    let wfi_glosses = if options.include_wfi_glosses {
        extract::wfi_glosses(
            &graph,
            &snapshot.project.vernacular_writing_systems,
            &snapshot.project.analysis_writing_systems,
        )
    } else {
        BTreeMap::new()
    };
    warnings.extend(spelling_warnings);
    let (ldml, ldml_warning) = read_sibling_writing_system_store(path);
    let store_label = writing_system_store_label(path);
    fwbackup::apply_writing_system_store(
        &mut snapshot,
        &ldml,
        ldml_warning,
        &filename_stem,
        &store_label,
        &mut warnings,
    );
    Ok((
        snapshot,
        ImportReport {
            warnings,
            stored_analyses,
            wordform_spellings,
            wfi_glosses,
        },
    ))
}

/// As [`import_file`], but also returns the [`InventoryDelta`] derived from the same import's
/// [`pg_snapshot::SelectionRecorder`] -- a violated invariant is this crate's own bookkeeping bug,
/// so it panics naming the violation rather than returning an untrustworthy measurement.
pub fn import_file_measured(
    path: &Path,
) -> Result<(Snapshot, ImportReport, InventoryDelta), ImportError> {
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("fwbackup"))
    {
        return fwbackup::import_fwbackup_measured(path);
    }
    let graph = xml::parse_fwdata_with_observer(path, None, true, true)?;
    let filename_stem = file_stem(path);
    let (mut snapshot, mut warnings, recorder) =
        extract::extract_recording(&graph, &filename_stem)?;
    let stored_analyses =
        extract::stored_analyses(&graph, &snapshot.project.vernacular_writing_systems);
    let (wordform_spellings, spelling_warnings) =
        extract::wordform_spellings(&graph, &snapshot.project.vernacular_writing_systems);
    let wfi_glosses = extract::wfi_glosses(
        &graph,
        &snapshot.project.vernacular_writing_systems,
        &snapshot.project.analysis_writing_systems,
    );
    warnings.extend(spelling_warnings);
    let (ldml, ldml_warning) = read_sibling_writing_system_store(path);
    let store_label = writing_system_store_label(path);
    fwbackup::apply_writing_system_store(
        &mut snapshot,
        &ldml,
        ldml_warning,
        &filename_stem,
        &store_label,
        &mut warnings,
    );
    if let Err(violation) = recorder.check_invariants() {
        panic!("import_file_measured: selection recorder invariant violated: {violation}");
    }
    let (inventory, issues) = recorder.finish();
    Ok((
        snapshot,
        ImportReport {
            warnings,
            stored_analyses,
            wordform_spellings,
            wfi_glosses,
        },
        InventoryDelta::from_stage(inventory, issues),
    ))
}

/// Every file besides `path` that [`import_file`] reads, as (name, bytes) sorted by name: a plain `.fwdata`'s sibling `WritingSystemStore/*.ldml` files. A `.fwbackup` carries its own copies inside the archive, so it has none. A caller that keys on an import's result must key on these bytes too.
pub fn import_side_inputs(path: &Path) -> std::io::Result<Vec<(String, Vec<u8>)>> {
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("fwbackup"))
    {
        return Ok(Vec::new());
    }
    let Some(parent) = path.parent() else {
        return Ok(Vec::new());
    };
    let entries = match std::fs::read_dir(parent.join("WritingSystemStore")) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry_path = entry?.path();
        if entry_path.extension().and_then(|e| e.to_str()) != Some("ldml") {
            continue;
        }
        let name = entry_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        files.push((name, std::fs::read(&entry_path)?));
    }
    files.sort();
    Ok(files)
}

/// Reads every `WritingSystemStore/*.ldml` file next to `fwdata_path`; an unreadable store returns an unreadable-store warning, while a missing default vernacular LDML is warned by `apply_writing_system_store`.
fn read_sibling_writing_system_store(
    fwdata_path: &Path,
) -> (Vec<(String, String)>, Option<Warning>) {
    let Some(parent) = fwdata_path.parent() else {
        return (Vec::new(), None);
    };
    let project_name = file_stem(fwdata_path);
    let dir = parent.join("WritingSystemStore");
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Vec::new(), None),
        Err(_) => {
            return (
                Vec::new(),
                Some(writing_system_store_warning(&project_name)),
            )
        }
    };
    let mut pairs = Vec::new();
    let mut warning = None;
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => {
                warning.get_or_insert_with(|| writing_system_store_warning(&project_name));
                continue;
            }
        };
        let entry_path = entry.path();
        if entry_path.extension().and_then(|e| e.to_str()) != Some("ldml") {
            continue;
        }
        let Some(tag) = entry_path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_string)
        else {
            continue;
        };
        match std::fs::read_to_string(&entry_path) {
            Ok(text) => pairs.push((tag, text)),
            Err(_) => {
                warning.get_or_insert_with(|| writing_system_store_warning(&project_name));
            }
        }
    }
    (pairs, warning)
}

fn writing_system_store_label(fwdata_path: &Path) -> String {
    fwdata_path
        .parent()
        .map(|p| p.join("WritingSystemStore"))
        .unwrap_or_else(|| std::path::PathBuf::from("WritingSystemStore"))
        .display()
        .to_string()
}

fn writing_system_store_warning(project_name: &str) -> Warning {
    Warning::new(
        extract::codes::WRITING_SYSTEM_STORE_UNREADABLE,
        format!("Writing-system data for FieldWorks project '{project_name}' could not be read."),
    )
    .with_subject(
        FwObjectRef::new(FwClass::Project)
            .name(project_name)
            .project_settings()
            .field("WritingSystemStore"),
    )
}

fn missing_writing_system_ldml_warning(
    project_name: &str,
    tag: &str,
    store_label: &str,
) -> Warning {
    Warning::new(
        extract::codes::MISSING_WRITING_SYSTEM_LDML,
        format!(
            "No LDML file found for default vernacular writing system '{tag}' in '{store_label}'; using default word characters."
        ),
    )
    .with_subject(
        FwObjectRef::new(FwClass::Project)
            .name(project_name)
            .project_settings()
            .field("WritingSystemStore"),
    )
}

pub(crate) fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}
