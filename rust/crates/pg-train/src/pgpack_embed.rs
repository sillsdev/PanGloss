//! Canonical `MLV1` vocabulary builder, `META.semanticHash` reader, and `.pgpack` v2 `MLM1`/`MLV1` embedder.

use std::collections::BTreeMap;

use pg_pack::{
    read_pack_with_limits, write_pack_v2, PackLimits, PackV2Sections, PgPackError, ReadPack,
    CONTAINER_VERSION, SECTION_FLAG_GZIP,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::pgbase1::TargetInventory;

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
    #[error("container version {0} does not support unsigned MLM1/MLV1 sections (expected v2)")]
    UnsupportedContainerVersion(u32),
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
