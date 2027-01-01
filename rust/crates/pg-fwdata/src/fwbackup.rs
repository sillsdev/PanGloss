//! `.fwbackup` zip support: the embedded `.fwdata` plus its `WritingSystemStore/*.ldml` exemplars.

use std::io::Read;
use std::path::Path;

use unicode_normalization::UnicodeNormalization;

use pg_snapshot::{InventoryDelta, Snapshot, Warning};

use crate::{extract, xml, ImportError, ImportOptions, ImportReport};

/// The embedded `.fwdata` graph, the archive member's stem, and each exemplar LDML as (name, text).
type BackupContents = (xml::RawGraph, String, Vec<(String, String)>);

/// Uncompressed `.fwdata` entry ceiling matching `pg-fwmd`.
const MAX_FWDATA_BYTES: u64 = 512 * 1024 * 1024;
/// Uncompressed LDML entry ceiling to keep crafted backups from exhausting memory.
const MAX_LDML_BYTES: u64 = 16 * 1024 * 1024;
/// Cumulative uncompressed ceiling across all `WritingSystemStore/*.ldml` entries in one backup.
const MAX_LDML_TOTAL_BYTES: u64 = 64 * 1024 * 1024;

fn size_limit_error(entry_name: &str, max_bytes: u64) -> ImportError {
    ImportError::Backup(format!(
        "{entry_name}: uncompressed size exceeds {max_bytes} bytes"
    ))
}

fn is_top_level_fwdata(raw_name: &str) -> bool {
    let normalized = raw_name.replace('\\', "/");
    !normalized.contains('/') && normalized.to_ascii_lowercase().ends_with(".fwdata")
}

/// Reads a bounded UTF-8 zip entry, rejecting payloads whose streamed bytes exceed `max_bytes` (callers check `entry.size()` before reading).
pub(crate) fn read_limited_string<R: Read>(
    entry: R,
    entry_name: &str,
    max_bytes: u64,
) -> Result<String, ImportError> {
    let mut limited = entry.take(max_bytes.saturating_add(1));
    let mut bytes = Vec::new();
    limited
        .read_to_end(&mut bytes)
        .map_err(|e| ImportError::Backup(format!("{entry_name}: {e}")))?;
    if bytes.len() as u64 > max_bytes {
        return Err(size_limit_error(entry_name, max_bytes));
    }
    String::from_utf8(bytes).map_err(|e| ImportError::Backup(format!("{entry_name}: {e}")))
}

/// Parses a bounded `.fwdata` zip entry, rejecting payloads whose streamed bytes exceed `max_bytes`.
#[cfg(test)]
pub(crate) fn parse_limited_fwdata<R: Read>(
    entry: R,
    entry_name: &str,
    max_bytes: u64,
) -> Result<xml::RawGraph, ImportError> {
    parse_limited_fwdata_with_observer(entry, entry_name, max_bytes, None, true, true)
}

fn parse_limited_fwdata_with_observer<R: Read>(
    entry: R,
    entry_name: &str,
    max_bytes: u64,
    observer: Option<&mut dyn xml::FwdataRtObserver>,
    retain_stored: bool,
    retain_glosses: bool,
) -> Result<xml::RawGraph, ImportError> {
    let mut limited = entry.take(max_bytes.saturating_add(1));
    let result = xml::parse_fwdata_reader_with_observer(
        std::io::BufReader::with_capacity(xml::FWDATA_BUF_CAPACITY, &mut limited),
        observer,
        retain_stored,
        retain_glosses,
    );
    if limited.limit() == 0 {
        return Err(size_limit_error(entry_name, max_bytes));
    }
    result
}

/// Reads the embedded `.fwdata` graph plus exemplar LDML, shared by `import_fwbackup_with_observer`/`import_fwbackup_measured`.
#[cfg(test)]
fn read_backup_with_limits(
    path: &Path,
    max_fwdata_bytes: u64,
    max_ldml_bytes: u64,
    max_ldml_total_bytes: u64,
) -> Result<BackupContents, ImportError> {
    read_backup_with_limits_inner(
        path,
        max_fwdata_bytes,
        max_ldml_bytes,
        max_ldml_total_bytes,
        None,
        true,
        true,
    )
}

fn read_backup_with_limits_inner(
    path: &Path,
    max_fwdata_bytes: u64,
    max_ldml_bytes: u64,
    max_ldml_total_bytes: u64,
    observer: Option<&mut dyn xml::FwdataRtObserver>,
    retain_stored: bool,
    retain_glosses: bool,
) -> Result<BackupContents, ImportError> {
    let file = std::fs::File::open(path).map_err(ImportError::Io)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| ImportError::Backup(format!("{}: {e}", path.display())))?;

    let mut fwdata_entry: Option<(usize, String)> = None;
    let mut ldml: Vec<(String, String)> = Vec::new();
    let mut ldml_total_bytes: u64 = 0;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| ImportError::Backup(e.to_string()))?;
        let name = entry.name().to_string();
        if is_top_level_fwdata(&name) {
            fwdata_entry = Some((i, name));
        } else if let Some(tag) = name
            .strip_prefix("WritingSystemStore/")
            .and_then(|n| n.strip_suffix(".ldml"))
            .filter(|n| !n.contains('/'))
        {
            if entry.size() > max_ldml_bytes {
                return Err(size_limit_error(&name, max_ldml_bytes));
            }
            let remaining = max_ldml_total_bytes.saturating_sub(ldml_total_bytes);
            if entry.size() > remaining {
                return Err(ImportError::Backup(format!(
                    "{name}: total LDML uncompressed size exceeds {max_ldml_total_bytes} bytes"
                )));
            }
            let entry_cap = max_ldml_bytes.min(remaining);
            let text = read_limited_string(entry, &name, entry_cap)?;
            ldml_total_bytes = ldml_total_bytes.saturating_add(text.len() as u64);
            ldml.push((tag.to_string(), text));
        }
    }
    let (fwdata_index, fwdata_name) = fwdata_entry.ok_or_else(|| {
        ImportError::Backup(format!("{}: no top-level .fwdata entry", path.display()))
    })?;

    let graph = {
        let entry = archive
            .by_index(fwdata_index)
            .map_err(|e| ImportError::Backup(e.to_string()))?;
        if entry.size() > max_fwdata_bytes {
            return Err(size_limit_error(&fwdata_name, max_fwdata_bytes));
        }
        parse_limited_fwdata_with_observer(
            entry,
            &fwdata_name,
            max_fwdata_bytes,
            observer,
            retain_stored,
            retain_glosses,
        )?
    };
    let stem = crate::file_stem(Path::new(&fwdata_name));
    Ok((graph, stem, ldml))
}

/// Applies LDML settings, records readability provenance, and warns if unreadable or missing the default vernacular LDML.
pub(crate) fn apply_writing_system_store(
    snapshot: &mut Snapshot,
    ldml: &[(String, String)],
    read_warning: Option<Warning>,
    project_name: &str,
    store_label: &str,
    warnings: &mut Vec<Warning>,
) {
    apply_ldml(snapshot, ldml);
    let project = &snapshot.project;
    let truncated = ldml.iter().any(|(tag, text)| {
        let listed = project.vernacular_writing_systems.contains(tag)
            || project.analysis_writing_systems.contains(tag);
        listed && !crate::writing_system::is_whole(text)
    });
    let unreadable_warning = read_warning
        .or_else(|| truncated.then(|| crate::writing_system_store_warning(project_name)));
    // Keep writing_systems_read gated only on readability so missing LDML preserves completeness semantics.
    snapshot.conversion_provenance.writing_systems_read = Some(unreadable_warning.is_none());
    if let Some(warning) = unreadable_warning {
        warnings.push(warning);
    } else if let Some(tag) = snapshot.project.vernacular_writing_systems.first() {
        if !ldml.iter().any(|(t, _)| t == tag) {
            warnings.push(crate::missing_writing_system_ldml_warning(
                project_name,
                tag,
                store_label,
            ));
        }
    }
}

/// Applies the LDML display settings and the default vernacular writing system's exemplar characters onto `snapshot`; a plain `.fwdata` calls it with its sibling `WritingSystemStore/` too.
pub(crate) fn apply_ldml(snapshot: &mut Snapshot, ldml: &[(String, String)]) {
    apply_writing_systems(snapshot, ldml);
    apply_exemplars(snapshot, ldml);
}

fn apply_writing_systems(snapshot: &mut Snapshot, ldml: &[(String, String)]) {
    let project = &mut snapshot.project;
    let mut found: Vec<pg_snapshot::WritingSystem> = Vec::new();
    for tag in project
        .vernacular_writing_systems
        .iter()
        .chain(&project.analysis_writing_systems)
    {
        let seen = found.iter().any(|ws| ws.tag == *tag);
        if let (false, Some((_, text))) = (seen, ldml.iter().find(|(t, _)| t == tag)) {
            found.push(crate::writing_system::from_ldml(tag, text));
        }
    }
    project.writing_systems = found;
}

fn apply_exemplars(snapshot: &mut Snapshot, ldml: &[(String, String)]) {
    if let Some(default_ws) = snapshot.project.vernacular_writing_systems.first().cloned() {
        if let Some((_, text)) = ldml.iter().find(|(tag, _)| *tag == default_ws) {
            snapshot.project.exemplar_characters = exemplar_characters_from_ldml(text);
        }
    }
}

pub(crate) fn import_fwbackup_with_observer(
    path: &Path,
    options: ImportOptions,
    observer: Option<&mut dyn xml::FwdataRtObserver>,
) -> Result<(Snapshot, ImportReport), ImportError> {
    let (graph, stem, ldml) = read_backup_with_limits_inner(
        path,
        MAX_FWDATA_BYTES,
        MAX_LDML_BYTES,
        MAX_LDML_TOTAL_BYTES,
        observer,
        options.include_stored_analyses,
        options.include_wfi_glosses,
    )?;
    let (mut snapshot, mut warnings) = if options.lean {
        extract::extract_lean(&graph, &stem)?
    } else {
        extract::extract(&graph, &stem)?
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
        std::collections::BTreeMap::new()
    };
    warnings.extend(spelling_warnings);
    let store_label = format!("{}:WritingSystemStore", path.display());
    apply_writing_system_store(
        &mut snapshot,
        &ldml,
        None,
        &stem,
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

/// As `import_fwbackup_with_observer`, but also returns the `InventoryDelta`; panics if the recorder's own invariants are violated rather than return an untrustworthy measurement.
pub(crate) fn import_fwbackup_measured(
    path: &Path,
) -> Result<(Snapshot, ImportReport, InventoryDelta), ImportError> {
    let (graph, stem, ldml) = read_backup_with_limits_inner(
        path,
        MAX_FWDATA_BYTES,
        MAX_LDML_BYTES,
        MAX_LDML_TOTAL_BYTES,
        None,
        true,
        true,
    )?;
    let (mut snapshot, mut warnings, recorder) = extract::extract_recording(&graph, &stem)?;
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
    let store_label = format!("{}:WritingSystemStore", path.display());
    apply_writing_system_store(
        &mut snapshot,
        &ldml,
        None,
        &stem,
        &store_label,
        &mut warnings,
    );
    if let Err(violation) = recorder.check_invariants() {
        panic!("import_fwbackup_measured: selection recorder invariant violated: {violation}");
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

/// Text elements of the LDML main exemplar set (UnicodeSet syntax), NFD.
pub(crate) fn exemplar_characters_from_ldml(ldml: &str) -> Vec<String> {
    let Some(set) = exemplar_set_text(ldml) else {
        return Vec::new();
    };
    parse_unicode_set(&set)
        .into_iter()
        .map(|s| s.nfd().collect::<String>())
        .collect()
}

fn exemplar_set_text(ldml: &str) -> Option<String> {
    // Only the *main* set: the element with no `type` attribute (auxiliary/index/punctuation carry one).
    let mut rest = ldml;
    while let Some(start) = rest.find("<exemplarCharacters") {
        let after = &rest[start + "<exemplarCharacters".len()..];
        let close = after.find('>')?;
        let attrs = &after[..close];
        let body_start = close + 1;
        let end = after[body_start..].find("</exemplarCharacters>")?;
        let body = &after[body_start..body_start + end];
        if !attrs.contains("type=") {
            return Some(body.trim().to_string());
        }
        rest = &after[body_start + end..];
    }
    None
}

fn parse_unicode_set(set: &str) -> Vec<String> {
    let inner = set.trim().trim_start_matches('[').trim_end_matches(']');
    let chars: Vec<char> = inner.chars().collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    // Reads one atom (a literal char or a \uXXXX escape) at `i`, returning it and the next index.
    let read_atom = |i: usize| -> Option<(char, usize)> {
        let c = *chars.get(i)?;
        if c == '\\' {
            if chars.get(i + 1) == Some(&'u') {
                let hex: String = chars.get(i + 2..i + 6)?.iter().collect();
                let cp = u32::from_str_radix(&hex, 16).ok()?;
                return Some((char::from_u32(cp)?, i + 6));
            }
            return Some((*chars.get(i + 1)?, i + 2));
        }
        Some((c, i + 1))
    };
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '{' {
            let mut j = i + 1;
            let mut cluster = String::new();
            while j < chars.len() && chars[j] != '}' {
                match read_atom(j) {
                    Some((ch, nj)) => {
                        cluster.push(ch);
                        j = nj;
                    }
                    None => break,
                }
            }
            if !cluster.is_empty() {
                out.push(cluster);
            }
            i = j + 1;
            continue;
        }
        let Some((lo, ni)) = read_atom(i) else { break };
        if chars.get(ni) == Some(&'-') {
            if let Some((hi, nj)) = read_atom(ni + 1) {
                if hi >= lo {
                    for cp in (lo as u32)..=(hi as u32) {
                        if let Some(ch) = char::from_u32(cp) {
                            out.push(ch.to_string());
                        }
                    }
                    i = nj;
                    continue;
                }
            }
        }
        out.push(lo.to_string());
        i = ni;
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests;
