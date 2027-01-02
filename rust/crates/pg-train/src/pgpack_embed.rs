//! Canonical `MLV1` vocabulary builder, `META.semanticHash` reader, and `.pgpack` v2 `MLM1`/`MLV1`/`SWGT` embedder.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use pg_pack::{
    read_pack_with_limits, replace_speller_weights_section_v2, write_pack_v2, PackLimits,
    PackV2Sections, PgPackError, ReadPack, CONTAINER_VERSION, DEFAULT_MAX_SPELLER_WEIGHTS_BYTES,
    SECTION_FLAG_GZIP,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::pgbase1::TargetInventory;

static EMBED_TMP_SEQ: AtomicU64 = AtomicU64::new(0);
const MAX_TMP_STEM_BYTES: usize = 120;
const MAX_TMP_RETRIES: usize = 64;

const PGGR_MAGIC: &[u8; 4] = b"PGGR";
const PGGT_MAGIC: &[u8; 4] = b"PGGT";
const GUID_FORMAT_VERSION: u32 = 2;
const GUID_MARK: u8 = 0x01;
const GUID_REF_LEN: usize = 4;
const GUID_LEN: usize = 16;
const GUID_TEXT_LEN: usize = 36;
const DASHES: [usize; 4] = [8, 13, 18, 23];
const HEX: &[u8; 16] = b"0123456789abcdef";
const MAX_EXPANDED_META_BYTES: usize = 64 * 1024 * 1024;

/// Errors returned while reading `META.semanticHash`, building `MLV1`, or embedding `MLM1`/`MLV1` into a `.pgpack`.
#[derive(Debug, Error)]
pub enum PgPackEmbedError {
    #[error(transparent)]
    Pack(#[from] PgPackError),
    #[error(
        "container version {0} does not support unsigned MLM1/MLV1/SWGT sections (expected v2)"
    )]
    UnsupportedContainerVersion(u32),
    #[error("invalid SWGT speller-weights payload: {0}")]
    InvalidSpellerWeights(String),
    #[error("I/O error for {path}: {detail}")]
    Io { path: String, detail: String },
    #[error("pack META section is missing")]
    MissingMeta,
    #[error("pack META section is gzip-compressed; pass --grammar-hash explicitly")]
    CompressedMeta,
    #[error("pack RUNT section is gzip-compressed; pass --grammar-hash explicitly")]
    CompressedRunt,
    #[error("invalid META payload: {0}")]
    InvalidMeta(String),
    #[error("duplicate {table} key in TargetInventory: {key:?}")]
    DuplicateKey { table: &'static str, key: String },
    #[error("serialization error: {0}")]
    Serialize(String),
}

/// Exact `MLV1` UTF-8 JSON vocabulary index matching `pg-service`'s `MorphLmVocab` (`version == 1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mlv1Vocab {
    pub version: u32,
    pub root_to_id: BTreeMap<String, usize>,
    pub pos_to_id: BTreeMap<String, usize>,
    pub morph_to_id: BTreeMap<String, usize>,
    pub slot_to_id: BTreeMap<String, usize>,
}

fn insert_unique(
    map: &mut BTreeMap<String, usize>,
    table: &'static str,
    key: &str,
    idx: usize,
) -> Result<(), PgPackEmbedError> {
    if map.contains_key(key) {
        return Err(PgPackEmbedError::DuplicateKey {
            table,
            key: key.to_owned(),
        });
    }
    map.insert(key.to_owned(), idx);
    Ok(())
}

impl Mlv1Vocab {
    /// Build a deterministic `MLV1` v1 vocabulary index directly from a `TargetInventory`.
    pub fn from_inventory(inv: &TargetInventory) -> Result<Self, PgPackEmbedError> {
        let mut root_to_id = BTreeMap::new();
        for (i, k) in inv.roots.iter().enumerate() {
            insert_unique(&mut root_to_id, "roots", k, i)?;
        }
        let mut pos_to_id = BTreeMap::new();
        for (i, p) in inv.pos.iter().enumerate() {
            insert_unique(&mut pos_to_id, "pos", &p.key, i)?;
        }
        let mut morph_to_id = BTreeMap::new();
        for (i, m) in inv.morphs.iter().enumerate() {
            insert_unique(&mut morph_to_id, "morphs", &m.key, i)?;
        }
        let mut slot_to_id = BTreeMap::new();
        for (i, s) in inv.slots.iter().enumerate() {
            insert_unique(&mut slot_to_id, "slots", &s.key, i)?;
        }
        Ok(Self {
            version: 1,
            root_to_id,
            pos_to_id,
            morph_to_id,
            slot_to_id,
        })
    }

    /// Serialize to canonical compact UTF-8 JSON bytes (keys sorted via `BTreeMap`).
    pub fn to_canonical_json_bytes(&self) -> Result<Vec<u8>, PgPackEmbedError> {
        serde_json::to_vec(self).map_err(|e| PgPackEmbedError::Serialize(e.to_string()))
    }
}

/// Build canonical `MLV1` JSON bytes and their SHA-256 content digest.
///
/// Note: this digest identifies the serialized `MLV1` bytes and is NOT `pg-service`'s
/// `inventory_digest_of(grammar)` `vocab_hash` stamped into `PGMLM1`.
pub fn build_mlv1_and_hash(inv: &TargetInventory) -> Result<(Vec<u8>, [u8; 32]), PgPackEmbedError> {
    let bytes = Mlv1Vocab::from_inventory(inv)?.to_canonical_json_bytes()?;
    let digest = Sha256::digest(&bytes);
    let mut hash = [0u8; 32];
    hash.copy_from_slice(&digest);
    Ok((bytes, hash))
}

/// Derive the 32-byte `grammar_hash` bound into `PGMLM1` from a `.pgpack`'s `META.semanticHash`.
pub fn read_pack_grammar_hash(pack_bytes: &[u8]) -> Result<[u8; 32], PgPackEmbedError> {
    let read = read_pack_with_limits(pack_bytes, PackLimits::untrusted_native())?;
    read_pack_grammar_hash_from_read(&read)
}

/// Derive `META.semanticHash` from an already-validated `ReadPack`.
pub fn read_pack_grammar_hash_from_read(read: &ReadPack) -> Result<[u8; 32], PgPackEmbedError> {
    if read.container_version != CONTAINER_VERSION {
        return Err(PgPackEmbedError::UnsupportedContainerVersion(
            read.container_version,
        ));
    }
    let meta_raw = read
        .meta_payload
        .as_deref()
        .ok_or(PgPackEmbedError::MissingMeta)?;
    if read.meta_flags & SECTION_FLAG_GZIP != 0 {
        return Err(PgPackEmbedError::CompressedMeta);
    }

    let expanded = if meta_raw.starts_with(PGGR_MAGIC) {
        if read.runtime_flags & SECTION_FLAG_GZIP != 0 {
            return Err(PgPackEmbedError::CompressedRunt);
        }
        let table = read_pggt_table(&read.runtime_payload)?;
        expand_pggr(meta_raw, table, MAX_EXPANDED_META_BYTES)?
    } else {
        meta_raw.to_vec()
    };

    let meta_val: serde_json::Value = serde_json::from_slice(&expanded)
        .map_err(|e| PgPackEmbedError::InvalidMeta(format!("invalid META JSON: {e}")))?;
    let raw_hash = meta_val
        .get("semanticHash")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            PgPackEmbedError::InvalidMeta("META missing required 'semanticHash' string".to_owned())
        })?;
    decode_hex_32(raw_hash).ok_or_else(|| {
        PgPackEmbedError::InvalidMeta(format!(
            "META 'semanticHash' is not a valid 64-hex SHA-256 string: {raw_hash:?}"
        ))
    })
}

/// Insert or replace both `MLM1` and `MLV1` unsigned sections in a container v2 `.pgpack` in one pass.
pub fn embed_mlm1_and_mlv1_v2(
    pack_bytes: &[u8],
    mlm1_bytes: &[u8],
    mlv1_bytes: &[u8],
) -> Result<Vec<u8>, PgPackEmbedError> {
    let read = read_pack_with_limits(pack_bytes, PackLimits::untrusted_native())?;
    embed_mlm1_and_mlv1_from_read(&read, mlm1_bytes, mlv1_bytes)
}

/// Summary emitted after embedding `SWGT` speller weights into a `.pgpack` v2 container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwgtEmbedSummary {
    pub pack_out: String,
    pub swgt_bytes: usize,
    pub embedded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_reason: Option<String>,
}

const REQUIRED_SWGT_FORMAT_LINE: &str = "format = \"pangloss-suggest-weights/v1\"";
const REQUIRED_SWGT_SECTIONS: &[&str] = &[
    "[edit]",
    "[variant]",
    "[tier]",
    "[wordlist]",
    "[frequency]",
    "[keyboard]",
];

fn is_non_empty_quoted_value(raw: &str) -> bool {
    let inner = raw
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| raw.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')));
    inner.is_some_and(|s| !s.trim().is_empty())
}

// Lightweight structural precheck; full numeric and key validation runs in pg-service SuggestWeights::from_text on load.
fn validate_swgt_toml(swgt_toml: &str) -> Result<(), PgPackEmbedError> {
    let text = swgt_toml.strip_prefix('\u{feff}').unwrap_or(swgt_toml);
    if text.trim().is_empty() {
        return Err(PgPackEmbedError::InvalidSpellerWeights(
            "TOML payload must be non-empty".to_owned(),
        ));
    }
    if swgt_toml.len() as u64 > DEFAULT_MAX_SPELLER_WEIGHTS_BYTES {
        return Err(PgPackEmbedError::InvalidSpellerWeights(format!(
            "payload size {} bytes exceeds limit of {} bytes",
            swgt_toml.len(),
            DEFAULT_MAX_SPELLER_WEIGHTS_BYTES
        )));
    }
    let mut seen_format = false;
    let mut seen_language = false;
    let mut in_section = false;
    let mut seen_sections = std::collections::BTreeSet::new();
    for (idx, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let name = line[1..line.len() - 1].trim();
            if name.is_empty() || name.contains('[') || name.contains(']') {
                return Err(PgPackEmbedError::InvalidSpellerWeights(format!(
                    "line {}: malformed section header `{line}`",
                    idx + 1
                )));
            }
            in_section = true;
            seen_sections.insert(line);
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            return Err(PgPackEmbedError::InvalidSpellerWeights(format!(
                "line {}: expected `[section]` or `key = value`, got `{line}`",
                idx + 1
            )));
        };
        let key = key.trim();
        let val = val.trim();
        if key.is_empty() || val.is_empty() {
            return Err(PgPackEmbedError::InvalidSpellerWeights(format!(
                "line {}: empty key or value in `{line}`",
                idx + 1
            )));
        }
        if val.contains("\"\"\"") || val.contains("'''") {
            return Err(PgPackEmbedError::InvalidSpellerWeights(format!(
                "line {}: multiline strings are not permitted in SWGT TOML",
                idx + 1
            )));
        }
        if !in_section {
            if line == REQUIRED_SWGT_FORMAT_LINE {
                seen_format = true;
            } else if key == "language" {
                let val_no_comment = val.split('#').next().unwrap_or(val).trim();
                if !is_non_empty_quoted_value(val_no_comment) {
                    return Err(PgPackEmbedError::InvalidSpellerWeights(format!(
                        "line {}: `language` must be a non-empty quoted string",
                        idx + 1
                    )));
                }
                seen_language = true;
            }
        }
    }
    if !seen_format {
        return Err(PgPackEmbedError::InvalidSpellerWeights(format!(
            "missing required header `{REQUIRED_SWGT_FORMAT_LINE}`"
        )));
    }
    if !seen_language {
        return Err(PgPackEmbedError::InvalidSpellerWeights(
            "missing required header `language = \"...\"`".to_owned(),
        ));
    }
    for section in REQUIRED_SWGT_SECTIONS {
        if !seen_sections.contains(section) {
            return Err(PgPackEmbedError::InvalidSpellerWeights(format!(
                "missing required section `{section}`"
            )));
        }
    }
    Ok(())
}

/// Insert or replace the unsigned `SWGT` speller-weights section in a container v2 `.pgpack` byte buffer.
pub fn embed_speller_weights_v2(
    pack_bytes: &[u8],
    swgt_toml: &str,
) -> Result<Vec<u8>, PgPackEmbedError> {
    validate_swgt_toml(swgt_toml)?;
    let swgt_bytes = swgt_toml.as_bytes();
    let limits = PackLimits::untrusted_native();
    // replace_speller_weights_section_v2 validates container v2 and size limits; re-read output once.
    let out =
        replace_speller_weights_section_v2(pack_bytes, Some(swgt_bytes), limits).map_err(|e| {
            match e {
                PgPackError::UnsupportedVersion { found: v } => {
                    PgPackEmbedError::UnsupportedContainerVersion(v)
                }
                other => PgPackEmbedError::Pack(other),
            }
        })?;
    read_pack_with_limits(&out, limits)?;
    Ok(out)
}

/// Atomically embed `swgt_toml` into `pack_in`'s unsigned `SWGT` section and write to `pack_out`.
pub fn embed_speller_weights_into_pgpack(
    pack_in: &Path,
    pack_out: &Path,
    swgt_toml: &str,
) -> Result<SwgtEmbedSummary, PgPackEmbedError> {
    let limits = PackLimits::untrusted_native();
    let max_total = limits.version.max_total_bytes;
    let file = File::open(pack_in).map_err(|e| PgPackEmbedError::Io {
        path: pack_in.display().to_string(),
        detail: e.to_string(),
    })?;
    let meta = file.metadata().map_err(|e| PgPackEmbedError::Io {
        path: pack_in.display().to_string(),
        detail: e.to_string(),
    })?;
    if meta.len() > max_total {
        return Err(PgPackEmbedError::Io {
            path: pack_in.display().to_string(),
            detail: format!(
                "file size {} bytes exceeds limit of {max_total} bytes",
                meta.len()
            ),
        });
    }
    let mut existing = Vec::new();
    file.take(max_total.saturating_add(1))
        .read_to_end(&mut existing)
        .map_err(|e| PgPackEmbedError::Io {
            path: pack_in.display().to_string(),
            detail: e.to_string(),
        })?;
    if existing.len() as u64 > max_total {
        return Err(PgPackEmbedError::Io {
            path: pack_in.display().to_string(),
            detail: format!("file exceeds limit of {max_total} bytes"),
        });
    }

    let updated = embed_speller_weights_v2(&existing, swgt_toml)?;
    write_file_atomic(pack_out, &updated)?;
    Ok(SwgtEmbedSummary {
        pack_out: pack_out.display().to_string(),
        swgt_bytes: swgt_toml.len(),
        embedded: true,
        skipped_reason: None,
    })
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn write_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), PgPackEmbedError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| PgPackEmbedError::Io {
                path: parent.display().to_string(),
                detail: format!("mkdir: {e}"),
            })?;
        }
    }
    let raw_stem = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("pgpack");
    let stem = truncate_utf8(raw_stem, MAX_TMP_STEM_BYTES);
    let mut created = None;
    for _ in 0..MAX_TMP_RETRIES {
        let seq = EMBED_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = path.with_file_name(format!(".{stem}.{}.{seq}.tmp", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
        {
            Ok(f) => {
                created = Some((tmp_path, f));
                break;
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(PgPackEmbedError::Io {
                    path: path.display().to_string(),
                    detail: format!("create temp file: {e}"),
                });
            }
        }
    }
    let Some((tmp_path, mut f)) = created else {
        return Err(PgPackEmbedError::Io {
            path: path.display().to_string(),
            detail: "exhausted unique temp file names".to_owned(),
        });
    };
    let res = (|| -> std::io::Result<()> {
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp_path);
        return Err(PgPackEmbedError::Io {
            path: path.display().to_string(),
            detail: e.to_string(),
        });
    }
    Ok(())
}

/// Write a container v2 `.pgpack` from an already-validated `ReadPack`, replacing `MLM1` and `MLV1`.
pub fn embed_mlm1_and_mlv1_from_read(
    read: &ReadPack,
    mlm1_bytes: &[u8],
    mlv1_bytes: &[u8],
) -> Result<Vec<u8>, PgPackEmbedError> {
    if read.container_version != CONTAINER_VERSION {
        return Err(PgPackEmbedError::UnsupportedContainerVersion(
            read.container_version,
        ));
    }
    let out = write_pack_v2(
        &read.manifest,
        &PackV2Sections {
            runtime_payload: &read.runtime_payload,
            runtime_flags: read.runtime_flags,
            foma_payload: &read.foma_payload,
            meta_payload: read.meta_payload.as_deref(),
            meta_flags: read.meta_flags,
            screen_payload: read.screen_payload.as_deref(),
            screen_flags: read.screen_flags,
            tier0_payload: read.tier0_payload.as_deref(),
            training_payload: read.training_payload.as_deref(),
            morphlm_payload: Some(mlm1_bytes),
            morphlm_vocab_payload: Some(mlv1_bytes),
            speller_weights_payload: read.speller_weights_payload.as_deref(),
        },
    )?;
    // Validate the assembled container against runtime untrusted limits.
    read_pack_with_limits(&out, PackLimits::untrusted_native())?;
    Ok(out)
}

fn read_pggt_table(runtime_payload: &[u8]) -> Result<&[u8], PgPackEmbedError> {
    if !runtime_payload.starts_with(PGGT_MAGIC) {
        return Err(PgPackEmbedError::InvalidMeta(
            "META references PGGR GUID table absent from RUNT".to_owned(),
        ));
    }
    if runtime_payload.len() < 12 {
        return Err(PgPackEmbedError::InvalidMeta(
            "truncated PGGT header in RUNT".to_owned(),
        ));
    }
    let version = u32::from_le_bytes(runtime_payload[4..8].try_into().unwrap());
    if version != GUID_FORMAT_VERSION {
        return Err(PgPackEmbedError::InvalidMeta(format!(
            "unsupported PGGT version {version}"
        )));
    }
    let count = u32::from_le_bytes(runtime_payload[8..12].try_into().unwrap()) as usize;
    let table_len = count
        .checked_mul(GUID_LEN)
        .ok_or_else(|| PgPackEmbedError::InvalidMeta("PGGT table length overflow".to_owned()))?;
    let end = 12usize
        .checked_add(table_len)
        .ok_or_else(|| PgPackEmbedError::InvalidMeta("PGGT table end overflow".to_owned()))?;
    runtime_payload.get(12..end).ok_or_else(|| {
        PgPackEmbedError::InvalidMeta("truncated PGGT GUID table in RUNT".to_owned())
    })
}

fn expand_pggr(
    raw_meta: &[u8],
    table: &[u8],
    max_bytes: usize,
) -> Result<Vec<u8>, PgPackEmbedError> {
    if raw_meta.len() < 8 {
        return Err(PgPackEmbedError::InvalidMeta(
            "truncated PGGR header in META".to_owned(),
        ));
    }
    let version = u32::from_le_bytes(raw_meta[4..8].try_into().unwrap());
    if version != GUID_FORMAT_VERSION {
        return Err(PgPackEmbedError::InvalidMeta(format!(
            "unsupported PGGR version {version}"
        )));
    }
    let body = &raw_meta[8..];
    let n_guids = table.len() / GUID_LEN;
    let mut out = Vec::with_capacity(body.len());
    let mut at = 0usize;
    while at < body.len() {
        let Some(rel) = body[at..].iter().position(|&b| b == GUID_MARK) else {
            let tail = body.len() - at;
            if out.len().checked_add(tail).is_none_or(|n| n > max_bytes) {
                return Err(PgPackEmbedError::InvalidMeta(
                    "expanded META exceeds limit".to_owned(),
                ));
            }
            out.extend_from_slice(&body[at..]);
            break;
        };
        let mark = at + rel;
        if out.len().checked_add(rel).is_none_or(|n| n > max_bytes) {
            return Err(PgPackEmbedError::InvalidMeta(
                "expanded META exceeds limit".to_owned(),
            ));
        }
        out.extend_from_slice(&body[at..mark]);
        if mark + GUID_REF_LEN > body.len() {
            return Err(PgPackEmbedError::InvalidMeta(
                "truncated PGGR GUID reference".to_owned(),
            ));
        }
        let hi = body[mark + 1];
        let mid = body[mark + 2];
        let lo = body[mark + 3];
        if (hi | mid | lo) & 0x80 != 0 {
            return Err(PgPackEmbedError::InvalidMeta(
                "malformed PGGR GUID reference".to_owned(),
            ));
        }
        let slot = ((hi as usize) << 14) | ((mid as usize) << 7) | (lo as usize);
        if slot >= n_guids {
            return Err(PgPackEmbedError::InvalidMeta(format!(
                "PGGR GUID slot {slot} outside RUNT table ({n_guids})"
            )));
        }
        if out
            .len()
            .checked_add(GUID_TEXT_LEN)
            .is_none_or(|n| n > max_bytes)
        {
            return Err(PgPackEmbedError::InvalidMeta(
                "expanded META exceeds limit".to_owned(),
            ));
        }
        let guid = &table[slot * GUID_LEN..(slot + 1) * GUID_LEN];
        push_guid(&mut out, guid);
        at = mark + GUID_REF_LEN;
    }
    Ok(out)
}

fn push_guid(out: &mut Vec<u8>, guid: &[u8]) {
    let mut text = [b'-'; GUID_TEXT_LEN];
    let mut at = 0usize;
    for &byte in guid {
        if DASHES.contains(&at) {
            at += 1;
        }
        text[at] = HEX[usize::from(byte >> 4)];
        text[at + 1] = HEX[usize::from(byte & 0x0f)];
        at += 2;
    }
    out.extend_from_slice(&text);
}

/// Decode a 64-hex SHA-256 digest string (optional `sha256:` prefix) into 32 bytes.
pub fn decode_hex_32(text: &str) -> Option<[u8; 32]> {
    let raw = text.strip_prefix("sha256:").unwrap_or(text);
    if raw.len() != 64 {
        return None;
    }
    let b = raw.as_bytes();
    let mut out = [0u8; 32];
    for i in 0..32 {
        let hi = nibble(b[2 * i])?;
        let lo = nibble(b[2 * i + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_health::health::HealthReport;
    use pg_pack::{
        fingerprint_hex, fingerprint_v2_hex, sign, signature, write_pack_v1, PackManifest,
        RequiredRuntimeFeatures, SignatureState, CONTAINER_VERSION_V1, MANIFEST_SCHEMA_VERSION,
    };

    fn signed_v2_pack_with_siblings() -> (Vec<u8>, PackManifest) {
        let rt = b"rt";
        let foma = b"";
        let meta = br#"{"semanticHash":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#;
        let screen = b"scrn-bytes";
        let tier0 = b"t0ac-bytes";
        let trng = b"trng-bytes";
        let mlm = b"mlm-bytes";
        let mlv = b"mlv-bytes";
        let mut manifest = PackManifest {
            manifest_schema_version: MANIFEST_SCHEMA_VERSION,
            grammar_id: "pg1:swgt-test:0.67.0".to_owned(),
            package_fingerprint: fingerprint_v2_hex(
                rt,
                foma,
                Some(meta),
                Some(screen),
                Some(tier0),
            ),
            required_runtime_features: RequiredRuntimeFeatures {
                payload_format_version: CONTAINER_VERSION,
                runtime_operations: vec![],
                foma_feature_level: 1,
                hc_port_semver: (0, 67, 0),
                extensions: vec![],
            },
            fst_health: HealthReport::new(vec![]),
            backend_assessments: vec![],
            license: None,
            created_by: "pg-train-test".to_owned(),
            created_at: "2027-01-01T00:00:00Z".to_owned(),
            text_policy: None,
            signature: None,
        };
        let seed = [0x11u8; 32];
        let msg = signature::domain_separated_signed_bytes_v2(
            CONTAINER_VERSION,
            manifest.to_canonical_json().as_bytes(),
            rt,
            0,
            foma,
            Some(meta),
            0,
            Some(screen),
            0,
            Some(tier0),
        );
        manifest.signature = Some(sign(&seed, &msg, Some("k1".to_owned())));
        let bytes = write_pack_v2(
            &manifest,
            &PackV2Sections {
                runtime_payload: rt,
                runtime_flags: 0,
                foma_payload: foma,
                meta_payload: Some(meta),
                meta_flags: 0,
                screen_payload: Some(screen),
                screen_flags: 0,
                tier0_payload: Some(tier0),
                training_payload: Some(trng),
                morphlm_payload: Some(mlm),
                morphlm_vocab_payload: Some(mlv),
                speller_weights_payload: None,
            },
        )
        .unwrap();
        (bytes, manifest)
    }

    fn minimal_swgt_toml(lang: &str) -> String {
        format!(
            "format = \"pangloss-suggest-weights/v1\"\n\
             language = \"{lang}\"\n\
             [edit]\n[variant]\n[tier]\n[wordlist]\n[frequency]\n[keyboard]\n"
        )
    }

    #[test]
    fn embed_speller_weights_preserves_signature_and_unsigned_siblings() {
        let (pack, orig_manifest) = signed_v2_pack_with_siblings();
        let meta = br#"{"semanticHash":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#;
        let swgt = minimal_swgt_toml("swh");
        let dir = tempfile::tempdir().unwrap();
        let in_path = dir.path().join("in.pgpack");
        let out_path = dir.path().join("out.pgpack");
        fs::write(&in_path, &pack).unwrap();

        let summary = embed_speller_weights_into_pgpack(&in_path, &out_path, &swgt).unwrap();
        assert!(summary.embedded);
        assert_eq!(summary.skipped_reason, None);
        assert_eq!(summary.swgt_bytes, swgt.len());
        assert_eq!(summary.pack_out, out_path.display().to_string());

        let updated = fs::read(&out_path).unwrap();
        let read = read_pack_with_limits(&updated, PackLimits::untrusted_native()).unwrap();
        assert_eq!(read.signature_state, SignatureState::Valid);
        assert_eq!(
            read.manifest.package_fingerprint,
            orig_manifest.package_fingerprint
        );
        assert_eq!(read.meta_payload.as_deref(), Some(&meta[..]));
        assert_eq!(read.screen_payload.as_deref(), Some(&b"scrn-bytes"[..]));
        assert_eq!(read.tier0_payload.as_deref(), Some(&b"t0ac-bytes"[..]));
        assert_eq!(read.training_payload.as_deref(), Some(&b"trng-bytes"[..]));
        assert_eq!(read.morphlm_payload.as_deref(), Some(&b"mlm-bytes"[..]));
        assert_eq!(
            read.morphlm_vocab_payload.as_deref(),
            Some(&b"mlv-bytes"[..])
        );
        assert_eq!(
            read.speller_weights_payload.as_deref(),
            Some(swgt.as_bytes())
        );

        // In-place update with [morphlm] section also preserves signature and siblings.
        let swgt2 = format!(
            "{}[morphlm]\nlm_units_per_nat = 0.5\n",
            minimal_swgt_toml("tur")
        );
        let inplace = embed_speller_weights_into_pgpack(&out_path, &out_path, &swgt2).unwrap();
        assert_eq!(inplace.swgt_bytes, swgt2.len());
        let read2 = read_pack_with_limits(
            &fs::read(&out_path).unwrap(),
            PackLimits::untrusted_native(),
        )
        .unwrap();
        assert_eq!(read2.signature_state, SignatureState::Valid);
        assert_eq!(
            read2.speller_weights_payload.as_deref(),
            Some(swgt2.as_bytes())
        );
        assert_eq!(read2.training_payload.as_deref(), Some(&b"trng-bytes"[..]));
    }

    #[test]
    fn embed_speller_weights_rejects_empty_garbage_oversized_and_v1_pack() {
        let (pack, _) = signed_v2_pack_with_siblings();
        assert!(matches!(
            embed_speller_weights_v2(&pack, "   "),
            Err(PgPackEmbedError::InvalidSpellerWeights(_))
        ));
        let garbage = "a".repeat(DEFAULT_MAX_SPELLER_WEIGHTS_BYTES as usize);
        assert!(matches!(
            embed_speller_weights_v2(&pack, &garbage),
            Err(PgPackEmbedError::InvalidSpellerWeights(_))
        ));
        assert!(matches!(
            embed_speller_weights_v2(
                &pack,
                "format = \"pangloss-suggest-weights/v1\"\nlanguage = \"swh\"\n[edit]\n[variant]\n[tier]\n[wordlist]\n[keyboard]\n"
            ),
            Err(PgPackEmbedError::InvalidSpellerWeights(_))
        ));
        assert!(matches!(
            embed_speller_weights_v2(
                &pack,
                "format = \"pangloss-suggest-weights/v1\"\nlanguage = \"swh\"\n[edit]\n[variant]\n[tier]\n[wordlist]\n[frequency]\n"
            ),
            Err(PgPackEmbedError::InvalidSpellerWeights(_))
        ));
        assert!(matches!(
            embed_speller_weights_v2(
                &pack,
                "format = \"pangloss-suggest-weights/v1\"\n[edit]\n[variant]\n[tier]\n[wordlist]\n[frequency]\n[keyboard]\n"
            ),
            Err(PgPackEmbedError::InvalidSpellerWeights(_))
        ));
        assert!(matches!(
            embed_speller_weights_v2(
                &pack,
                "format = \"pangloss-suggest-weights/v1\"\nlanguage = \"   \"\n[edit]\n[variant]\n[tier]\n[wordlist]\n[frequency]\n[keyboard]\n"
            ),
            Err(PgPackEmbedError::InvalidSpellerWeights(_))
        ));
        assert!(matches!(
            embed_speller_weights_v2(
                &pack,
                &format!("{}bare_garbage\n", minimal_swgt_toml("swh"))
            ),
            Err(PgPackEmbedError::InvalidSpellerWeights(_))
        ));
        assert!(matches!(
            embed_speller_weights_v2(
                &pack,
                &format!("{}note = \"\"\"multi\"\"\"\n", minimal_swgt_toml("swh"))
            ),
            Err(PgPackEmbedError::InvalidSpellerWeights(_))
        ));
        let bom_valid = format!("\u{feff}{}", minimal_swgt_toml("swh"));
        let bom_out = embed_speller_weights_v2(&pack, &bom_valid).unwrap();
        let bom_read = read_pack_with_limits(&bom_out, PackLimits::untrusted_native()).unwrap();
        assert_eq!(
            bom_read.speller_weights_payload.as_deref(),
            Some(bom_valid.as_bytes())
        );

        let base = minimal_swgt_toml("swh");
        let pad_len = DEFAULT_MAX_SPELLER_WEIGHTS_BYTES as usize - base.len() - 2;
        let exact = format!("{base}# {}\n", "a".repeat(pad_len - 1));
        assert_eq!(exact.len(), DEFAULT_MAX_SPELLER_WEIGHTS_BYTES as usize);
        let exact_out = embed_speller_weights_v2(&pack, &exact).unwrap();
        let exact_read = read_pack_with_limits(&exact_out, PackLimits::untrusted_native()).unwrap();
        assert_eq!(
            exact_read.speller_weights_payload.as_deref(),
            Some(exact.as_bytes())
        );
        let huge = format!("{exact}\n");
        assert!(matches!(
            embed_speller_weights_v2(&pack, &huge),
            Err(PgPackEmbedError::InvalidSpellerWeights(_))
        ));

        let rt = b"rt";
        let foma = b"";
        let v1_manifest = PackManifest {
            manifest_schema_version: MANIFEST_SCHEMA_VERSION,
            grammar_id: "pg1:v1-test:0.67.0".to_owned(),
            package_fingerprint: fingerprint_hex(rt, foma),
            required_runtime_features: RequiredRuntimeFeatures {
                payload_format_version: CONTAINER_VERSION_V1,
                runtime_operations: vec![],
                foma_feature_level: 1,
                hc_port_semver: (0, 67, 0),
                extensions: vec![],
            },
            fst_health: HealthReport::new(vec![]),
            backend_assessments: vec![],
            license: None,
            created_by: "pg-train-test".to_owned(),
            created_at: "2027-01-01T00:00:00Z".to_owned(),
            text_policy: None,
            signature: None,
        };
        let v1_pack = write_pack_v1(&v1_manifest, rt, foma).unwrap();
        assert!(matches!(
            embed_speller_weights_v2(&v1_pack, &base),
            Err(PgPackEmbedError::UnsupportedContainerVersion(1))
        ));
    }

    #[test]
    fn embed_speller_weights_creates_missing_parent_and_errors_on_file_parent() {
        let (pack, _) = signed_v2_pack_with_siblings();
        let dir = tempfile::tempdir().unwrap();
        let in_path = dir.path().join("in.pgpack");
        fs::write(&in_path, &pack).unwrap();
        let swgt = minimal_swgt_toml("swh");

        let nested_out = dir.path().join("nested_missing").join("out.pgpack");
        let summary = embed_speller_weights_into_pgpack(&in_path, &nested_out, &swgt).unwrap();
        assert!(summary.embedded);
        assert!(nested_out.exists());

        let file_parent = dir.path().join("not_a_dir");
        fs::write(&file_parent, b"blocker").unwrap();
        let bad_out = file_parent.join("out.pgpack");
        let err = embed_speller_weights_into_pgpack(&in_path, &bad_out, &swgt).unwrap_err();
        assert!(
            matches!(err, PgPackEmbedError::Io { ref detail, .. } if detail.starts_with("mkdir:")),
            "got {err:?}"
        );
        assert!(!bad_out.exists());
    }
}
