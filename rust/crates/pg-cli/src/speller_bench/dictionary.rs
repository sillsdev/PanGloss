//! Built-in Spellbook Hunspell incumbent loader and evaluator for `speller-bench`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use pg_analyzer::{CasePolicy, DictionaryIdentity, DictionaryPack};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

/// Public-safe incumbent metadata with no local filesystem paths.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IncumbentMeta {
    pub kind: String,
    pub name: String,
    pub version: String,
    pub licence: String,
    pub source_url: Option<String>,
    pub source_sha256: String,
}

/// Optional `.pgdict.json` sidecar read for incumbent metadata when present beside `.aff`/`.dic`.
#[derive(Debug, Default, Deserialize)]
struct SidecarManifest {
    version: Option<String>,
    licence: Option<String>,
    source_url: Option<String>,
    max_edit_distance: Option<usize>,
    word_list: Option<String>,
}

/// Loaded Spellbook Hunspell pack paired with its public-safe metadata.
pub(crate) struct LoadedIncumbent {
    pub(crate) pack: DictionaryPack,
    pub(crate) meta: IncumbentMeta,
}

/// Resolves `--dictionary <prefix | file.aff | file.dic>` to `(prefix, aff_path, dic_path, manifest_path)`.
fn resolve_paths(input: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let path = Path::new(input);
    let prefix = match path.extension().and_then(|e| e.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("aff") || ext.eq_ignore_ascii_case("dic") => {
            path.with_extension("")
        }
        _ => path.to_path_buf(),
    };
    let stem = prefix
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "dictionary".to_string());
    let parent = prefix.parent().unwrap_or_else(|| Path::new(""));
    let aff = parent.join(format!("{stem}.aff"));
    let dic = parent.join(format!("{stem}.dic"));
    let manifest = parent.join(format!("{stem}.pgdict.json"));
    (prefix, aff, dic, manifest)
}

/// Loads a Spellbook Hunspell pack from a prefix or `.aff`/`.dic` path without requiring a manifest.
pub(crate) fn load_incumbent(
    language: &str,
    input: &str,
    licence_override: Option<&str>,
) -> Result<LoadedIncumbent, String> {
    let (prefix, aff_path, dic_path, manifest_path) = resolve_paths(input);
    let name = prefix
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "hunspell".to_string());
    let read = |path: &Path| {
        std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))
    };
    let aff = read(&aff_path)?;
    let dic = read(&dic_path)?;
    let mut hasher = Sha256::new();
    hasher.update(aff.as_bytes());
    hasher.update(dic.as_bytes());

    let sidecar = if manifest_path.is_file() {
        let raw = read(&manifest_path)?;
        hasher.update(raw.as_bytes());
        serde_json::from_str::<SidecarManifest>(&raw)
            .map_err(|e| format!("{}: {e}", manifest_path.display()))?
    } else {
        SidecarManifest::default()
    };
    let word_list = match &sidecar.word_list {
        Some(file_name) => {
            let list_path = manifest_path.with_file_name(file_name);
            let raw = read(&list_path)?;
            hasher.update(raw.as_bytes());
            raw.lines()
                .map(str::trim)
                .filter(|w| !w.is_empty())
                .map(str::to_owned)
                .collect()
        }
        None => Vec::new(),
    };
    let source_sha256: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let version = sidecar.version.unwrap_or_else(|| "unknown".to_string());
    let licence = licence_override
        .map(str::to_owned)
        .or(sidecar.licence)
        .unwrap_or_else(|| "unknown".to_string());
    let identity = DictionaryIdentity {
        language: language.to_string(),
        source_id: name.clone(),
        source_sha256: source_sha256.clone(),
        version: version.clone(),
        licence: licence.clone(),
    };
    let mut pack = DictionaryPack::new(identity, &aff, &dic)?.with_word_list(word_list);
    if let Some(bound) = sidecar.max_edit_distance {
        pack = pack.with_max_edit_distance(bound);
    }
    Ok(LoadedIncumbent {
        pack,
        meta: IncumbentMeta {
            kind: "hunspell".to_string(),
            name,
            version,
            licence,
            source_url: sidecar.source_url,
            source_sha256,
        },
    })
}

/// Checks whether the incumbent dictionary accepts `word` using `written-then-lower` case policy.
pub(crate) fn accepts(pack: &DictionaryPack, word: &str) -> bool {
    let nfc: String = word.nfc().collect();
    if nfc.is_empty() || nfc.chars().any(char::is_whitespace) {
        return false;
    }
    pack.accepts_with_policy(&nfc, CasePolicy::WrittenThenLower)
        .is_some()
}

/// Returns up to `top_k` NFC-deduplicated suggestions within `max_edits` with word-break candidates demoted last.
pub(crate) fn suggest(
    pack: &DictionaryPack,
    word: &str,
    max_edits: u64,
    top_k: usize,
    casing: Option<&str>,
) -> (Vec<String>, bool, bool) {
    let nfc: String = word.nfc().collect();
    if nfc.is_empty() || nfc.chars().count() > pg_service::ops::suggest::MAX_WORD_CHARS {
        return (Vec::new(), false, false);
    }
    let Some(raw) = pack.suggest_words(&nfc, pg_service::ops::suggest::MAX_WORD_CHARS) else {
        return (Vec::new(), false, false);
    };
    let cap = max_edits.min(pack.max_edit_distance() as u64);
    let mut seen = HashSet::new();
    let mut kept = Vec::new();
    for candidate in raw {
        let candidate: String = candidate.nfc().collect();
        if candidate == nfc
            || !seen.insert(candidate.clone())
            || !pg_service::ops::suggest_dictionary::within_edit_cap(&nfc, &candidate, cap, casing)
        {
            continue;
        }
        kept.push(candidate);
    }
    // Demote multi-word break suggestions after single-word corrections.
    kept.sort_by_key(|item| item.chars().any(char::is_whitespace));
    kept.truncate(top_k);
    (kept, true, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_paths_accepts_aff_dic_or_prefix() {
        let (_, a1, d1, m1) = resolve_paths("/tmp/dicts/xx_XX.aff");
        let (_, a2, d2, m2) = resolve_paths("/tmp/dicts/xx_XX.dic");
        let (_, a3, d3, m3) = resolve_paths("/tmp/dicts/xx_XX");
        assert_eq!(a1, a2);
        assert_eq!(a2, a3);
        assert_eq!(d1, d2);
        assert_eq!(d2, d3);
        assert_eq!(m1, m2);
        assert_eq!(m2, m3);
    }

    #[test]
    fn load_incumbent_licence_precedence() {
        let dir = tempfile::tempdir().expect("tempdir");
        let aff = dir.path().join("syn_XX.aff");
        let dic = dir.path().join("syn_XX.dic");
        let sidecar = dir.path().join("syn_XX.pgdict.json");
        std::fs::write(&aff, "SET UTF-8\nTRY atk\n").expect("write aff");
        std::fs::write(&dic, "2\nkat\ntak\n").expect("write dic");
        let prefix = dir.path().join("syn_XX").display().to_string();

        // No sidecar and no CLI override -> "unknown".
        let no_sidecar = load_incumbent("und", &prefix, None).expect("load without sidecar");
        assert_eq!(no_sidecar.meta.licence, "unknown");

        // Sidecar present and no CLI override -> sidecar licence.
        std::fs::write(&sidecar, r#"{"licence": "LGPL-3.0"}"#).expect("write sidecar");
        let from_sidecar = load_incumbent("und", &prefix, None).expect("load with sidecar");
        assert_eq!(from_sidecar.meta.licence, "LGPL-3.0");

        // Sidecar present and CLI override set -> CLI override wins.
        let overridden =
            load_incumbent("und", &prefix, Some("MPL-2.0")).expect("load with override");
        assert_eq!(overridden.meta.licence, "MPL-2.0");
    }
}
