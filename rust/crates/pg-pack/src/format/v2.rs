//! Container v2 tagged section directory framing (`#138`).
//!
//! ```text
//! 0..8     magic            "PGLOPACK"
//! 8..12    version          u32 LE (= 2)
//! 12..16   section_count    u32 LE (1..=16)
//! 16..     dir[count]       24 bytes each: { tag: [u8; 4], flags: u32 LE, offset: u64 LE, len: u64 LE }
//! ..       payloads         contiguous, zero gaps, MNFT first
//! ..       digest[32]       SHA-256 over bytes[0..EOF-32]
//! ```

use sha2::{Digest, Sha256};

use super::{
    add_unpacked_checked, check_foma_gzip_limits, check_gzip_stream_limits, check_section_limit,
    fingerprint_v2_hex, limits_for_version, validate_health_schema, validate_manifest_schema,
    PackLimits, PgPackError, ReadPack, CONTAINER_VERSION, DIGEST_LEN, GZIP_MAGIC, MAGIC, MAGIC_LEN,
    VERSION_LEN,
};
use crate::manifest::PackManifest;
use crate::signature::{self, SignatureState};

/// Maximum number of directory entries accepted in a container v2 header.
pub const MAX_SECTIONS_V2: u32 = 16;
/// Fixed stride in bytes of one container v2 section directory entry.
pub const SECTION_DIR_ENTRY_LEN: usize = 24;
/// Fixed prefix length before the v2 section directory (`magic[8] + version u32 + count u32`).
pub const V2_HEADER_PREFIX_LEN: usize = MAGIC_LEN + VERSION_LEN + 4;

/// Directory flag bit marking a section payload as gzip-compressed (pure-Rust `flate2`/`miniz_oxide`).
pub const SECTION_FLAG_GZIP: u32 = 1 << 0;
/// Bitmask of all recognized v2 section directory flags; any other bit is rejected before allocation.
pub const KNOWN_SECTION_FLAGS: u32 = SECTION_FLAG_GZIP;

pub const TAG_MNFT: [u8; 4] = *b"MNFT";
pub const TAG_RUNT: [u8; 4] = *b"RUNT";
pub const TAG_FOMA: [u8; 4] = *b"FOMA";
pub const TAG_META: [u8; 4] = *b"META";
pub const TAG_SCRN: [u8; 4] = *b"SCRN";
pub const TAG_T0AC: [u8; 4] = *b"T0AC";
pub const TAG_TRNG: [u8; 4] = *b"TRNG";
pub const TAG_MLM1: [u8; 4] = *b"MLM1";
pub const TAG_MLV1: [u8; 4] = *b"MLV1";
pub const TAG_SWGT: [u8; 4] = *b"SWGT";

/// Default per-section cap (256 KiB) for the optional unsigned `SWGT` speller-weights payload.
pub const DEFAULT_MAX_SPELLER_WEIGHTS_BYTES: u64 = 256 * 1024;

/// Borrowed v2 sections passed to [`write_pack_v2`].
#[derive(Debug, Clone, Copy)]
pub struct PackV2Sections<'a> {
    pub runtime_payload: &'a [u8],
    pub runtime_flags: u32,
    pub foma_payload: &'a [u8],
    pub meta_payload: Option<&'a [u8]>,
    pub meta_flags: u32,
    pub screen_payload: Option<&'a [u8]>,
    pub screen_flags: u32,
    pub tier0_payload: Option<&'a [u8]>,
    pub training_payload: Option<&'a [u8]>,
    pub morphlm_payload: Option<&'a [u8]>,
    pub morphlm_vocab_payload: Option<&'a [u8]>,
    pub speller_weights_payload: Option<&'a [u8]>,
}

impl<'a> PackV2Sections<'a> {
    pub const fn minimal(runtime_payload: &'a [u8], foma_payload: &'a [u8]) -> Self {
        Self {
            runtime_payload,
            runtime_flags: 0,
            foma_payload,
            meta_payload: None,
            meta_flags: 0,
            screen_payload: None,
            screen_flags: 0,
            tier0_payload: None,
            training_payload: None,
            morphlm_payload: None,
            morphlm_vocab_payload: None,
            speller_weights_payload: None,
        }
    }
}

#[derive(Clone, Copy)]
enum TagSlot {
    Mnft = 0,
    Runt = 1,
    Foma = 2,
    Meta = 3,
    Scrn = 4,
    T0ac = 5,
    Trng = 6,
    MorphLm = 7,
    MorphLmVocab = 8,
    SpellerWeights = 9,
}

const fn tag_slot(tag: [u8; 4]) -> Option<TagSlot> {
    match &tag {
        b"MNFT" => Some(TagSlot::Mnft),
        b"RUNT" => Some(TagSlot::Runt),
        b"FOMA" => Some(TagSlot::Foma),
        b"META" => Some(TagSlot::Meta),
        b"SCRN" => Some(TagSlot::Scrn),
        b"T0AC" => Some(TagSlot::T0ac),
        b"TRNG" => Some(TagSlot::Trng),
        b"MLM1" => Some(TagSlot::MorphLm),
        b"MLV1" => Some(TagSlot::MorphLmVocab),
        b"SWGT" => Some(TagSlot::SpellerWeights),
        _ => None,
    }
}

fn tag_allows_gzip(slot: TagSlot) -> bool {
    matches!(slot, TagSlot::Runt | TagSlot::Meta | TagSlot::Scrn)
}

fn validate_section_flags(tag: [u8; 4], slot: TagSlot, flags: u32) -> Result<(), PgPackError> {
    if flags & !KNOWN_SECTION_FLAGS != 0 {
        return Err(PgPackError::UnknownSectionFlags { flags });
    }
    if flags & SECTION_FLAG_GZIP != 0 && !tag_allows_gzip(slot) {
        return Err(PgPackError::SectionFlagsNotAllowed { tag, flags });
    }
    Ok(())
}

fn tag_label(slot: TagSlot) -> &'static str {
    match slot {
        TagSlot::Mnft => "manifest",
        TagSlot::Runt => "runtime payload",
        TagSlot::Foma => "foma payload",
        TagSlot::Meta => "metadata payload",
        TagSlot::Scrn => "screen payload",
        TagSlot::T0ac => "tier0 payload",
        TagSlot::Trng => "training payload",
        TagSlot::MorphLm => "morphlm payload",
        TagSlot::MorphLmVocab => "morphlm vocab payload",
        TagSlot::SpellerWeights => "speller weights payload",
    }
}

/// Writes a container v2 `.pgpack` with a tagged section directory.
pub fn write_pack_v2(
    manifest: &PackManifest,
    sections: &PackV2Sections<'_>,
) -> Result<Vec<u8>, PgPackError> {
    let limits = limits_for_version(CONTAINER_VERSION)
        .expect("CONTAINER_VERSION must always have limits registered for itself");
    write_pack_v2_with_limits(manifest, sections, limits)
}

fn write_pack_v2_with_limits(
    manifest: &PackManifest,
    sections: &PackV2Sections<'_>,
    limits: super::VersionLimits,
) -> Result<Vec<u8>, PgPackError> {
    validate_manifest_schema(manifest)?;
    validate_health_schema(manifest)?;
    if let Some(text_policy) = &manifest.text_policy {
        if text_policy.len() > super::DEFAULT_MAX_TEXT_POLICY_BYTES {
            return Err(PgPackError::TextPolicyExceedsLimit {
                declared: text_policy.len(),
                limit: super::DEFAULT_MAX_TEXT_POLICY_BYTES,
            });
        }
    }

    let expected_fp = fingerprint_v2_hex(
        sections.runtime_payload,
        sections.foma_payload,
        sections.meta_payload,
        sections.screen_payload,
        sections.tier0_payload,
    );
    if manifest.package_fingerprint != expected_fp {
        return Err(PgPackError::FingerprintMismatch);
    }

    let manifest_json = manifest.to_canonical_json();
    let manifest_bytes = manifest_json.as_bytes();

    // Canonical section list (stack-allocated, <= 9 entries).
    struct SectionSpec<'a> {
        tag: [u8; 4],
        flags: u32,
        data: &'a [u8],
        label: &'static str,
        limit: u64,
    }
    let mut entries: Vec<SectionSpec<'_>> = Vec::with_capacity(9);
    let mut push = |tag, flags, data, label, limit| {
        entries.push(SectionSpec {
            tag,
            flags,
            data,
            label,
            limit,
        });
    };
    push(
        TAG_MNFT,
        0,
        manifest_bytes,
        "manifest",
        limits.max_manifest_bytes,
    );
    push(
        TAG_RUNT,
        sections.runtime_flags,
        sections.runtime_payload,
        "runtime payload",
        limits.max_runtime_payload_bytes,
    );
    if !sections.foma_payload.is_empty() {
        push(
            TAG_FOMA,
            0,
            sections.foma_payload,
            "foma payload",
            limits.max_foma_payload_bytes,
        );
    }
    if let Some(meta) = sections.meta_payload {
        push(
            TAG_META,
            sections.meta_flags,
            meta,
            "metadata payload",
            limits.max_meta_bytes,
        );
    }
    if let Some(screen) = sections.screen_payload {
        push(
            TAG_SCRN,
            sections.screen_flags,
            screen,
            "screen payload",
            limits.max_screen_bytes,
        );
    }
    if let Some(tier0) = sections.tier0_payload {
        push(TAG_T0AC, 0, tier0, "tier0 payload", limits.max_tier0_bytes);
    }
    if let Some(training) = sections.training_payload {
        push(
            TAG_TRNG,
            0,
            training,
            "training payload",
            limits.max_training_bytes,
        );
    }
    if let Some(morphlm) = sections.morphlm_payload {
        push(
            TAG_MLM1,
            0,
            morphlm,
            "morphlm payload",
            limits.max_morphlm_bytes,
        );
    }
    if let Some(morphlm_vocab) = sections.morphlm_vocab_payload {
        push(
            TAG_MLV1,
            0,
            morphlm_vocab,
            "morphlm vocab payload",
            limits.max_morphlm_vocab_bytes,
        );
    }
    if let Some(speller_weights) = sections.speller_weights_payload {
        push(
            TAG_SWGT,
            0,
            speller_weights,
            "speller weights payload",
            limits.max_speller_weights_bytes,
        );
    }

    let section_count = entries.len() as u32;
    let header_end = (V2_HEADER_PREFIX_LEN as u64)
        .checked_add((section_count as u64) * (SECTION_DIR_ENTRY_LEN as u64))
        .ok_or(PgPackError::LengthOverflow)?;

    let mut running_offset = header_end;
    for entry in &entries {
        let slot = tag_slot(entry.tag).ok_or(PgPackError::UnknownSectionTag { tag: entry.tag })?;
        validate_section_flags(entry.tag, slot, entry.flags)?;
        check_section_limit(entry.label, entry.data.len() as u64, entry.limit)?;
        running_offset = running_offset
            .checked_add(entry.data.len() as u64)
            .ok_or(PgPackError::LengthOverflow)?;
    }

    let total = running_offset
        .checked_add(DIGEST_LEN as u64)
        .ok_or(PgPackError::LengthOverflow)?;
    if total > limits.max_total_bytes {
        return Err(PgPackError::TotalLengthExceedsLimit {
            declared: total,
            limit: limits.max_total_bytes,
        });
    }

    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&CONTAINER_VERSION.to_le_bytes());
    out.extend_from_slice(&section_count.to_le_bytes());

    let mut offset = header_end;
    for entry in &entries {
        out.extend_from_slice(&entry.tag);
        out.extend_from_slice(&entry.flags.to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        out.extend_from_slice(&(entry.data.len() as u64).to_le_bytes());
        offset += entry.data.len() as u64;
    }

    for entry in &entries {
        out.extend_from_slice(entry.data);
    }

    let digest = Sha256::digest(&out);
    out.extend_from_slice(&digest);
    Ok(out)
}

enum UnsignedSection<'a> {
    Training(Option<&'a [u8]>),
    MorphLm(Option<&'a [u8]>),
    MorphLmVocab(Option<&'a [u8]>),
    SpellerWeights(Option<&'a [u8]>),
}

fn replace_unsigned_section_v2(
    pack_bytes: &[u8],
    replacement: UnsignedSection<'_>,
    limits: PackLimits,
) -> Result<Vec<u8>, PgPackError> {
    if pack_bytes.len() < MAGIC_LEN + VERSION_LEN {
        return Err(PgPackError::TooShort {
            what: "container header",
            expected: MAGIC_LEN + VERSION_LEN,
            available: pack_bytes.len(),
        });
    }
    let found_magic: [u8; 8] = pack_bytes[..MAGIC_LEN].try_into().unwrap();
    if found_magic != MAGIC {
        return Err(PgPackError::BadMagic {
            expected: MAGIC,
            found: found_magic,
        });
    }
    let version = u32::from_le_bytes(
        pack_bytes[MAGIC_LEN..MAGIC_LEN + VERSION_LEN]
            .try_into()
            .unwrap(),
    );
    if version != CONTAINER_VERSION {
        return Err(PgPackError::UnsupportedVersion { found: version });
    }

    let version_limits = limits_for_version(CONTAINER_VERSION)
        .expect("CONTAINER_VERSION must always have limits registered for itself");
    let effective_limits = super::VersionLimits {
        max_manifest_bytes: limits
            .version
            .max_manifest_bytes
            .min(version_limits.max_manifest_bytes),
        max_runtime_payload_bytes: limits
            .version
            .max_runtime_payload_bytes
            .min(version_limits.max_runtime_payload_bytes),
        max_foma_payload_bytes: limits
            .version
            .max_foma_payload_bytes
            .min(version_limits.max_foma_payload_bytes),
        max_meta_bytes: limits
            .version
            .max_meta_bytes
            .min(version_limits.max_meta_bytes),
        max_screen_bytes: limits
            .version
            .max_screen_bytes
            .min(version_limits.max_screen_bytes),
        max_tier0_bytes: limits
            .version
            .max_tier0_bytes
            .min(version_limits.max_tier0_bytes),
        max_training_bytes: limits
            .version
            .max_training_bytes
            .min(version_limits.max_training_bytes),
        max_morphlm_bytes: limits
            .version
            .max_morphlm_bytes
            .min(version_limits.max_morphlm_bytes),
        max_morphlm_vocab_bytes: limits
            .version
            .max_morphlm_vocab_bytes
            .min(version_limits.max_morphlm_vocab_bytes),
        max_speller_weights_bytes: limits
            .version
            .max_speller_weights_bytes
            .min(version_limits.max_speller_weights_bytes),
        max_total_bytes: limits
            .version
            .max_total_bytes
            .min(version_limits.max_total_bytes),
    };
    match replacement {
        UnsignedSection::Training(Some(training)) => {
            check_section_limit(
                "training payload",
                training.len() as u64,
                effective_limits.max_training_bytes,
            )?;
        }
        UnsignedSection::MorphLm(Some(morphlm)) => {
            check_section_limit(
                "morphlm payload",
                morphlm.len() as u64,
                effective_limits.max_morphlm_bytes,
            )?;
        }
        UnsignedSection::MorphLmVocab(Some(morphlm_vocab)) => {
            check_section_limit(
                "morphlm vocab payload",
                morphlm_vocab.len() as u64,
                effective_limits.max_morphlm_vocab_bytes,
            )?;
        }
        UnsignedSection::SpellerWeights(Some(speller_weights)) => {
            check_section_limit(
                "speller weights payload",
                speller_weights.len() as u64,
                effective_limits.max_speller_weights_bytes,
            )?;
        }
        UnsignedSection::Training(None)
        | UnsignedSection::MorphLm(None)
        | UnsignedSection::MorphLmVocab(None)
        | UnsignedSection::SpellerWeights(None) => {}
    }

    let read = read_pack_v2(pack_bytes, limits)?;
    let (training_payload, morphlm_payload, morphlm_vocab_payload, speller_weights_payload) =
        match replacement {
            UnsignedSection::Training(training) => (
                training,
                read.morphlm_payload.as_deref(),
                read.morphlm_vocab_payload.as_deref(),
                read.speller_weights_payload.as_deref(),
            ),
            UnsignedSection::MorphLm(morphlm) => (
                read.training_payload.as_deref(),
                morphlm,
                read.morphlm_vocab_payload.as_deref(),
                read.speller_weights_payload.as_deref(),
            ),
            UnsignedSection::MorphLmVocab(morphlm_vocab) => (
                read.training_payload.as_deref(),
                read.morphlm_payload.as_deref(),
                morphlm_vocab,
                read.speller_weights_payload.as_deref(),
            ),
            UnsignedSection::SpellerWeights(speller_weights) => (
                read.training_payload.as_deref(),
                read.morphlm_payload.as_deref(),
                read.morphlm_vocab_payload.as_deref(),
                speller_weights,
            ),
        };
    write_pack_v2_with_limits(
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
            training_payload,
            morphlm_payload,
            morphlm_vocab_payload,
            speller_weights_payload,
        },
        effective_limits,
    )
}

/// Attaches, replaces, or removes the optional `TRNG` section in a container v2 `.pgpack`
/// without mutating `MNFT` (`package_fingerprint` or Ed25519 `signature`) or any analyzer section.
/// Recomputes only the directory offsets and the trailing outer SHA-256 integrity digest.
pub fn replace_training_section_v2(
    pack_bytes: &[u8],
    training_payload: Option<&[u8]>,
    limits: PackLimits,
) -> Result<Vec<u8>, PgPackError> {
    replace_unsigned_section_v2(
        pack_bytes,
        UnsignedSection::Training(training_payload),
        limits,
    )
}

/// Attaches, replaces, or removes the optional `MLM1` section in a container v2 `.pgpack`
/// without mutating `MNFT` (`package_fingerprint` or Ed25519 `signature`), `TRNG`, `MLV1`, or any
/// analyzer section. Recomputes only the directory offsets and the trailing outer SHA-256 digest.
pub fn replace_morphlm_section_v2(
    pack_bytes: &[u8],
    morphlm_payload: Option<&[u8]>,
    limits: PackLimits,
) -> Result<Vec<u8>, PgPackError> {
    replace_unsigned_section_v2(
        pack_bytes,
        UnsignedSection::MorphLm(morphlm_payload),
        limits,
    )
}

/// Attaches, replaces, or removes the optional `MLV1` section in a container v2 `.pgpack`
/// without mutating `MNFT` (`package_fingerprint` or Ed25519 `signature`), `TRNG`, `MLM1`, `SWGT`, or any
/// analyzer section. Recomputes only the directory offsets and the trailing outer SHA-256 digest.
pub fn replace_morphlm_vocab_section_v2(
    pack_bytes: &[u8],
    morphlm_vocab_payload: Option<&[u8]>,
    limits: PackLimits,
) -> Result<Vec<u8>, PgPackError> {
    replace_unsigned_section_v2(
        pack_bytes,
        UnsignedSection::MorphLmVocab(morphlm_vocab_payload),
        limits,
    )
}

/// Attaches, replaces, or removes the optional `SWGT` section in a container v2 `.pgpack`
/// without mutating `MNFT` (`package_fingerprint` or Ed25519 `signature`), `TRNG`, `MLM1`, `MLV1`, or any
/// analyzer section. Recomputes only the directory offsets and the trailing outer SHA-256 digest.
pub fn replace_speller_weights_section_v2(
    pack_bytes: &[u8],
    speller_weights_payload: Option<&[u8]>,
    limits: PackLimits,
) -> Result<Vec<u8>, PgPackError> {
    replace_unsigned_section_v2(
        pack_bytes,
        UnsignedSection::SpellerWeights(speller_weights_payload),
        limits,
    )
}

#[derive(Clone, Copy)]
struct SectionSlice<'a> {
    flags: u32,
    bytes: &'a [u8],
}

/// Validates and reads a container v2 `.pgpack` with zero heap allocation prior to SHA-256 check.
pub(super) fn read_pack_v2(bytes: &[u8], limits: PackLimits) -> Result<ReadPack, PgPackError> {
    let version_limits =
        limits_for_version(2).ok_or(PgPackError::UnsupportedVersion { found: 2 })?;

    if bytes.len() < V2_HEADER_PREFIX_LEN {
        return Err(PgPackError::TooShort {
            what: "container v2 header",
            expected: V2_HEADER_PREFIX_LEN,
            available: bytes.len(),
        });
    }
    let section_count = u32::from_le_bytes(
        bytes[MAGIC_LEN + VERSION_LEN..V2_HEADER_PREFIX_LEN]
            .try_into()
            .unwrap(),
    );
    if section_count == 0 || section_count > MAX_SECTIONS_V2 {
        return Err(PgPackError::InvalidSectionCount {
            count: section_count,
            max: MAX_SECTIONS_V2,
        });
    }

    let dir_bytes = (section_count as usize)
        .checked_mul(SECTION_DIR_ENTRY_LEN)
        .ok_or(PgPackError::LengthOverflow)?;
    let header_end_usize = V2_HEADER_PREFIX_LEN
        .checked_add(dir_bytes)
        .ok_or(PgPackError::LengthOverflow)?;
    if bytes.len() < header_end_usize + DIGEST_LEN {
        return Err(PgPackError::TooShort {
            what: "container v2 directory",
            expected: header_end_usize + DIGEST_LEN,
            available: bytes.len(),
        });
    }

    let max_total = limits
        .version
        .max_total_bytes
        .min(version_limits.max_total_bytes);
    let available = bytes.len() as u64;
    let payload_end = available - (DIGEST_LEN as u64);

    // Zero-alloc directory walk: track seen tags with a bitmask and store slices in a fixed array.
    let mut seen_mask: u16 = 0;
    let mut expected_offset = header_end_usize as u64;
    let mut slices: [Option<SectionSlice<'_>>; 10] = [None; 10];

    for i in 0..(section_count as usize) {
        let entry_pos = V2_HEADER_PREFIX_LEN + i * SECTION_DIR_ENTRY_LEN;
        let tag: [u8; 4] = bytes[entry_pos..entry_pos + 4].try_into().unwrap();
        let flags = u32::from_le_bytes(bytes[entry_pos + 4..entry_pos + 8].try_into().unwrap());
        let offset = u64::from_le_bytes(bytes[entry_pos + 8..entry_pos + 16].try_into().unwrap());
        let len = u64::from_le_bytes(bytes[entry_pos + 16..entry_pos + 24].try_into().unwrap());

        let slot = tag_slot(tag).ok_or(PgPackError::UnknownSectionTag { tag })?;
        let bit = 1u16 << (slot as u8);
        if seen_mask & bit != 0 {
            return Err(PgPackError::DuplicateSectionTag { tag });
        }
        seen_mask |= bit;

        validate_section_flags(tag, slot, flags)?;
        if i == 0 && !matches!(slot, TagSlot::Mnft) {
            return Err(PgPackError::ManifestNotFirst);
        }
        if offset != expected_offset {
            return Err(PgPackError::NonContiguousSection {
                tag,
                expected_offset,
                actual_offset: offset,
            });
        }

        let section_limit = match slot {
            TagSlot::Mnft => limits
                .version
                .max_manifest_bytes
                .min(version_limits.max_manifest_bytes),
            TagSlot::Runt => limits
                .version
                .max_runtime_payload_bytes
                .min(version_limits.max_runtime_payload_bytes),
            TagSlot::Foma => limits
                .version
                .max_foma_payload_bytes
                .min(version_limits.max_foma_payload_bytes),
            TagSlot::Meta => limits
                .version
                .max_meta_bytes
                .min(version_limits.max_meta_bytes),
            TagSlot::Scrn => limits
                .version
                .max_screen_bytes
                .min(version_limits.max_screen_bytes),
            TagSlot::T0ac => limits
                .version
                .max_tier0_bytes
                .min(version_limits.max_tier0_bytes),
            TagSlot::Trng => limits
                .version
                .max_training_bytes
                .min(version_limits.max_training_bytes),
            TagSlot::MorphLm => limits
                .version
                .max_morphlm_bytes
                .min(version_limits.max_morphlm_bytes),
            TagSlot::MorphLmVocab => limits
                .version
                .max_morphlm_vocab_bytes
                .min(version_limits.max_morphlm_vocab_bytes),
            TagSlot::SpellerWeights => limits
                .version
                .max_speller_weights_bytes
                .min(version_limits.max_speller_weights_bytes),
        };
        check_section_limit(tag_label(slot), len, section_limit)?;

        let end = offset.checked_add(len).ok_or(PgPackError::LengthOverflow)?;
        let total = end
            .checked_add(DIGEST_LEN as u64)
            .ok_or(PgPackError::LengthOverflow)?;
        if total > max_total {
            return Err(PgPackError::TotalLengthExceedsLimit {
                declared: total,
                limit: max_total,
            });
        }
        if end > payload_end {
            return Err(PgPackError::Truncated {
                needed: total,
                available,
            });
        }
        slices[slot as usize] = Some(SectionSlice {
            flags,
            bytes: &bytes[offset as usize..end as usize],
        });
        expected_offset = end;
    }

    let needed = expected_offset
        .checked_add(DIGEST_LEN as u64)
        .ok_or(PgPackError::LengthOverflow)?;
    if needed > max_total {
        return Err(PgPackError::TotalLengthExceedsLimit {
            declared: needed,
            limit: max_total,
        });
    }
    if needed < available {
        return Err(PgPackError::TrailingBytes {
            extra: available - needed,
        });
    }

    let mnft = slices[TagSlot::Mnft as usize]
        .ok_or(PgPackError::MissingRequiredSection { tag: TAG_MNFT })?;
    let runt = slices[TagSlot::Runt as usize]
        .ok_or(PgPackError::MissingRequiredSection { tag: TAG_RUNT })?;
    let foma_bytes = slices[TagSlot::Foma as usize].map_or(&[][..], |s| s.bytes);
    let meta_slice = slices[TagSlot::Meta as usize];
    let scrn_slice = slices[TagSlot::Scrn as usize];
    let t0ac_slice = slices[TagSlot::T0ac as usize];
    let trng_slice = slices[TagSlot::Trng as usize];
    let mlm1_slice = slices[TagSlot::MorphLm as usize];
    let mlv1_slice = slices[TagSlot::MorphLmVocab as usize];
    let swgt_slice = slices[TagSlot::SpellerWeights as usize];

    // Sum non-gzipped section sizes before digest/parse/decompression.
    let foma_gzip_check = foma_bytes.starts_with(&GZIP_MAGIC)
        && (limits.max_foma_uncompressed_bytes.is_some()
            || limits.max_foma_compression_ratio.is_some()
            || (cfg!(feature = "foma-gzip-check") && limits.max_total_unpacked_bytes.is_some()));
    let mut total_unpacked: u64 = 0;
    let mut add_raw = |len: usize| -> Result<(), PgPackError> {
        total_unpacked =
            add_unpacked_checked(total_unpacked, len as u64, limits.max_total_unpacked_bytes)?;
        Ok(())
    };
    add_raw(mnft.bytes.len())?;
    if runt.flags & SECTION_FLAG_GZIP == 0 {
        add_raw(runt.bytes.len())?;
    }
    if !foma_gzip_check {
        add_raw(foma_bytes.len())?;
    }
    if let Some(meta) = meta_slice {
        if meta.flags & SECTION_FLAG_GZIP == 0 {
            add_raw(meta.bytes.len())?;
        }
    }
    if let Some(scrn) = scrn_slice {
        if scrn.flags & SECTION_FLAG_GZIP == 0 {
            add_raw(scrn.bytes.len())?;
        }
    }
    if let Some(t0ac) = t0ac_slice {
        add_raw(t0ac.bytes.len())?;
    }
    if let Some(trng) = trng_slice {
        add_raw(trng.bytes.len())?;
    }
    if let Some(mlm1) = mlm1_slice {
        add_raw(mlm1.bytes.len())?;
    }
    if let Some(mlv1) = mlv1_slice {
        add_raw(mlv1.bytes.len())?;
    }
    if let Some(swgt) = swgt_slice {
        add_raw(swgt.bytes.len())?;
    }

    // Structural-integrity digest over borrowed bytes before any heap allocation.
    let digest_bytes = &bytes[payload_end as usize..bytes.len()];
    let computed_digest = Sha256::digest(&bytes[0..payload_end as usize]);
    if computed_digest.as_slice() != digest_bytes {
        return Err(PgPackError::DigestMismatch);
    }

    let manifest_str = std::str::from_utf8(mnft.bytes)
        .map_err(|e| PgPackError::ManifestJson(format!("manifest is not valid UTF-8: {e}")))?;
    let manifest = PackManifest::from_json(manifest_str)
        .map_err(|e| PgPackError::ManifestJson(e.to_string()))?;
    validate_manifest_schema(&manifest)?;
    validate_health_schema(&manifest)?;
    if let Some(text_policy) = &manifest.text_policy {
        if text_policy.len() > limits.max_text_policy_bytes {
            return Err(PgPackError::TextPolicyExceedsLimit {
                declared: text_policy.len(),
                limit: limits.max_text_policy_bytes,
            });
        }
    }

    let expected_fp = fingerprint_v2_hex(
        runt.bytes,
        foma_bytes,
        meta_slice.map(|s| s.bytes),
        scrn_slice.map(|s| s.bytes),
        t0ac_slice.map(|s| s.bytes),
    );
    if manifest.package_fingerprint != expected_fp {
        return Err(PgPackError::FingerprintMismatch);
    }

    let signature_state = match &manifest.signature {
        None => SignatureState::Unsigned,
        Some(block) => {
            let manifest_no_sig_json = manifest.without_signature().to_canonical_json();
            let message = signature::domain_separated_signed_bytes_v2(
                2,
                manifest_no_sig_json.as_bytes(),
                runt.bytes,
                runt.flags,
                foma_bytes,
                meta_slice.map(|s| s.bytes),
                meta_slice.map_or(0, |s| s.flags),
                scrn_slice.map(|s| s.bytes),
                scrn_slice.map_or(0, |s| s.flags),
                t0ac_slice.map(|s| s.bytes),
            );
            if signature::verify(block, &message) {
                SignatureState::Valid
            } else {
                SignatureState::Invalid
            }
        }
    };

    if limits.require_valid_signature {
        match signature_state {
            SignatureState::Valid => {}
            SignatureState::Unsigned => return Err(PgPackError::SignatureRequired),
            SignatureState::Invalid => return Err(PgPackError::InvalidSignature),
        }
    }

    if foma_gzip_check {
        let foma_unpacked = check_foma_gzip_limits(foma_bytes, &limits, total_unpacked)?;
        total_unpacked = add_unpacked_checked(
            total_unpacked,
            foma_unpacked,
            limits.max_total_unpacked_bytes,
        )?;
    }
    if runt.flags & SECTION_FLAG_GZIP != 0 {
        let section_max = limits
            .version
            .max_runtime_payload_bytes
            .min(version_limits.max_runtime_payload_bytes);
        let max_uncompressed = limits
            .max_foma_uncompressed_bytes
            .map_or(section_max, |cap| cap.min(section_max));
        let runt_unpacked = check_gzip_stream_limits(
            "runtime payload",
            runt.bytes,
            Some(max_uncompressed),
            limits.max_foma_compression_ratio,
            limits.foma_ratio_floor_bytes,
            total_unpacked,
            limits.max_total_unpacked_bytes,
        )?;
        total_unpacked = add_unpacked_checked(
            total_unpacked,
            runt_unpacked,
            limits.max_total_unpacked_bytes,
        )?;
    }
    if let Some(meta) = meta_slice {
        if meta.flags & SECTION_FLAG_GZIP != 0 {
            let section_max = limits
                .version
                .max_meta_bytes
                .min(version_limits.max_meta_bytes);
            let max_uncompressed = limits
                .max_foma_uncompressed_bytes
                .map_or(section_max, |cap| cap.min(section_max));
            let meta_unpacked = check_gzip_stream_limits(
                "metadata payload",
                meta.bytes,
                Some(max_uncompressed),
                limits.max_foma_compression_ratio,
                limits.foma_ratio_floor_bytes,
                total_unpacked,
                limits.max_total_unpacked_bytes,
            )?;
            total_unpacked = add_unpacked_checked(
                total_unpacked,
                meta_unpacked,
                limits.max_total_unpacked_bytes,
            )?;
        }
    }
    if let Some(scrn) = scrn_slice {
        if scrn.flags & SECTION_FLAG_GZIP != 0 {
            let section_max = limits
                .version
                .max_screen_bytes
                .min(version_limits.max_screen_bytes);
            let max_uncompressed = limits
                .max_foma_uncompressed_bytes
                .map_or(section_max, |cap| cap.min(section_max));
            let scrn_unpacked = check_gzip_stream_limits(
                "screen payload",
                scrn.bytes,
                Some(max_uncompressed),
                limits.max_foma_compression_ratio,
                limits.foma_ratio_floor_bytes,
                total_unpacked,
                limits.max_total_unpacked_bytes,
            )?;
            total_unpacked = add_unpacked_checked(
                total_unpacked,
                scrn_unpacked,
                limits.max_total_unpacked_bytes,
            )?;
        }
    }

    Ok(ReadPack {
        manifest,
        container_version: 2,
        runtime_payload: runt.bytes.to_vec(),
        runtime_flags: runt.flags,
        foma_payload: foma_bytes.to_vec(),
        meta_payload: meta_slice.map(|s| s.bytes.to_vec()),
        meta_flags: meta_slice.map_or(0, |s| s.flags),
        screen_payload: scrn_slice.map(|s| s.bytes.to_vec()),
        screen_flags: scrn_slice.map_or(0, |s| s.flags),
        tier0_payload: t0ac_slice.map(|s| s.bytes.to_vec()),
        training_payload: trng_slice.map(|s| s.bytes.to_vec()),
        morphlm_payload: mlm1_slice.map(|s| s.bytes.to_vec()),
        morphlm_vocab_payload: mlv1_slice.map(|s| s.bytes.to_vec()),
        speller_weights_payload: swgt_slice.map(|s| s.bytes.to_vec()),
        signature_state,
        total_unpacked_bytes: total_unpacked,
    })
}
