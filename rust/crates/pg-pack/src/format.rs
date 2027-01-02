//! The `.pgpack` container's exact physical byte layout. This module owns `write_pack`/`read_pack` and every typed failure
//! `PgPackError` names; nothing above this module touches raw bytes.
//!
//! # Byte layout (container version 1)
//!
//! ```text
//! offset  size   field
//! 0       8      magic            fixed PanGloss magic bytes (MAGIC)
//! 8       4      version          u32, little-endian (CONTAINER_VERSION)
//! 12      8      manifest_len     u64, little-endian
//! 20      8      runtime_len      u64, little-endian
//! 28      8      foma_len         u64, little-endian
//! 36      ..     manifest_bytes   manifest_len bytes: canonical UTF-8 JSON pack manifest
//! ..      ..     runtime_bytes    runtime_len bytes: opaque Rust-HermitCrab runtime payload
//! ..      ..     foma_bytes       foma_len bytes: opaque existing-foma binary-memory payload
//! ..      32     digest           SHA-256 over every byte at offset 0 up to (not including) this
//!                                 field -- i.e. magic+version+all three length prefixes+all three
//!                                 payload sections.
//! ```
//!
//! **Judgment call: the three length prefixes are grouped in a fixed-size header** (offsets
//! 12..36), rather than interleaved immediately before each of their own sections. Each section is
//! length-prefixed without mandating interleaving; grouping them
//! together is what makes the hard rule -- "EVERY length validated against versioned limits
//! BEFORE allocation" -- straightforward to enforce as a single up-front pass: `read_pack` reads
//! and validates all three declared lengths (bounds, overflow, per-section limit, total-package
//! limit) using only fixed-offset, fixed-size reads (never a length-dependent slice) before it
//! computes a single "does this container actually contain that many more bytes" check and only
//! then takes its first length-dependent slice. See `read_pack`'s own body comments for exactly
//! where allocation (`.to_vec()`/`String`/JSON parse, all of which allocate) first happens --
//! strictly after every length/limit/truncation/trailing-byte check has passed.
//!
//! The foma payload's *content* is an opaque byte blob in foma's own existing binary-memory
//! encoding (`fsm_read_binary_mem`) -- this module never parses it, per the hard rule against
//! inventing a second network format; this module's own tests below exercise that encoding
//! (`round_trip_with_real_foma_binary_payload_not_just_synthetic_ascii`, gzip magic bytes and all)
//! and plain-ASCII synthetic fixtures, since this module's byte-handling correctness must not
//! depend on which kind of content either section happens to carry. The Rust-HermitCrab runtime
//! payload is likewise opaque bytes from this module's point of view; its tests use synthetic byte
//! fixtures for that section.

use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::manifest::PackManifest;
use crate::signature::{self, SignatureState};

pub mod v2;

pub use v2::{
    replace_morphlm_section_v2, replace_morphlm_vocab_section_v2,
    replace_speller_weights_section_v2, replace_training_section_v2, write_pack_v2, PackV2Sections,
    DEFAULT_MAX_SPELLER_WEIGHTS_BYTES, KNOWN_SECTION_FLAGS, MAX_SECTIONS_V2, SECTION_DIR_ENTRY_LEN,
    SECTION_FLAG_GZIP, TAG_FOMA, TAG_META, TAG_MLM1, TAG_MLV1, TAG_MNFT, TAG_RUNT, TAG_SCRN,
    TAG_SWGT, TAG_T0AC, TAG_TRNG, V2_HEADER_PREFIX_LEN,
};

/// Fixed PanGloss magic bytes opening every `.pgpack` container.
pub const MAGIC: [u8; 8] = *b"PGLOPACK";
/// The container framing version this build writes by default (`2`). Distinct from
/// `crate::manifest::MANIFEST_SCHEMA_VERSION` (the manifest's own shape) and from
/// `crate::compat::RequiredRuntimeFeatures::payload_format_version` (the runtime payload's own
/// format) -- three independently-versioned dimensions. Container v1 reads remain supported.
pub const CONTAINER_VERSION: u32 = 2;
/// Legacy container framing version (still readable by `read_pack_with_limits`).
pub const CONTAINER_VERSION_V1: u32 = 1;

const MAGIC_LEN: usize = 8;
const VERSION_LEN: usize = 4;
const LEN_FIELD_SIZE: usize = 8;
/// magic + version + three u64 length prefixes.
const HEADER_LEN: usize = MAGIC_LEN + VERSION_LEN + 3 * LEN_FIELD_SIZE;
const DIGEST_LEN: usize = 32;
const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];

/// Default uncompressed floor (`1 MiB`) below which the compression-ratio check is skipped so tiny FSTs do not trip on gzip framing overhead.
pub const DEFAULT_FOMA_RATIO_FLOOR_BYTES: u64 = 1024 * 1024;
/// Default byte ceiling (`256 KiB`) reserved for embedded text-policy payloads.
pub const DEFAULT_MAX_TEXT_POLICY_BYTES: usize = 256 * 1024;

/// Versioned per-section and total byte ceilings. These are deliberately conservative, provisional
/// container-level allocation ceilings for this additive step -- distinct from, and not derived
/// from, `pg_health::health`'s FST-payload severity bands (which judge a *compiled FST's* health,
/// not this container's allocation safety) -- flagged as a judgment call for later calibration,
/// mirroring R6's own "final numerical calibration is a late gate" stance for its own budgets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionLimits {
    pub max_manifest_bytes: u64,
    pub max_runtime_payload_bytes: u64,
    pub max_foma_payload_bytes: u64,
    pub max_meta_bytes: u64,
    pub max_screen_bytes: u64,
    pub max_tier0_bytes: u64,
    pub max_training_bytes: u64,
    pub max_morphlm_bytes: u64,
    pub max_morphlm_vocab_bytes: u64,
    pub max_speller_weights_bytes: u64,
    pub max_total_bytes: u64,
}

/// Container, decompression, text-policy, and signature limits enforced by `read_pack_with_limits`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackLimits {
    pub version: VersionLimits,
    /// Upper bound on any section's uncompressed size when gzip-compressed; `None` disables the cap.
    pub max_foma_uncompressed_bytes: Option<u64>,
    /// Upper bound on the sum of unpacked byte sizes across all sections in a pack; `None` disables the cap.
    pub max_total_unpacked_bytes: Option<u64>,
    /// Upper bound on `uncompressed / compressed` for any gzipped section at or above `foma_ratio_floor_bytes`.
    pub max_foma_compression_ratio: Option<u32>,
    /// Minimum decompressed byte count before `max_foma_compression_ratio` applies.
    pub foma_ratio_floor_bytes: u64,
    /// Maximum byte size permitted for embedded text-policy payloads.
    pub max_text_policy_bytes: usize,
    /// When `true`, unsigned or invalidly signed packs fail closed with `SignatureRequired` or `InvalidSignature`.
    pub require_valid_signature: bool,
}

impl From<VersionLimits> for PackLimits {
    fn from(version: VersionLimits) -> Self {
        Self {
            version,
            max_foma_uncompressed_bytes: None,
            max_total_unpacked_bytes: None,
            max_foma_compression_ratio: None,
            foma_ratio_floor_bytes: DEFAULT_FOMA_RATIO_FLOOR_BYTES,
            max_text_policy_bytes: DEFAULT_MAX_TEXT_POLICY_BYTES,
            require_valid_signature: false,
        }
    }
}

impl PackLimits {
    /// Returns the section and total byte limits as a `VersionLimits`.
    pub const fn as_version_limits(&self) -> VersionLimits {
        self.version
    }

    /// Limits for trusted local v1 packs (`V1_LIMITS`, no gzip or unpacked-total cap, signature optional).
    pub const fn trusted_v1() -> Self {
        Self {
            version: V1_LIMITS,
            max_foma_uncompressed_bytes: None,
            max_total_unpacked_bytes: None,
            max_foma_compression_ratio: None,
            foma_ratio_floor_bytes: DEFAULT_FOMA_RATIO_FLOOR_BYTES,
            max_text_policy_bytes: DEFAULT_MAX_TEXT_POLICY_BYTES,
            require_valid_signature: false,
        }
    }

    /// Limits for trusted local v2 packs (reads both v1 and v2; no gzip or unpacked-total cap, signature optional).
    pub const fn trusted_v2() -> Self {
        Self {
            version: V2_LIMITS,
            max_foma_uncompressed_bytes: None,
            max_total_unpacked_bytes: None,
            max_foma_compression_ratio: None,
            foma_ratio_floor_bytes: DEFAULT_FOMA_RATIO_FLOOR_BYTES,
            max_text_policy_bytes: DEFAULT_MAX_TEXT_POLICY_BYTES,
            require_valid_signature: false,
        }
    }

    /// Limits for untrusted `.pgpack` inputs on native hosts (`200 MiB` total, `384 MiB` total unpacked, `128 MiB` screen, `64 MiB` meta, `2 MiB` tier0, `16 MiB` training, `16 MiB` morphlm, `8 MiB` morphlm vocab, `256 KiB` speller weights, `256 MiB` uncompressed foma, `100:1` ratio above `1 MiB`).
    pub const fn untrusted_native() -> Self {
        Self {
            version: VersionLimits {
                max_manifest_bytes: 4 * 1024 * 1024,
                max_runtime_payload_bytes: 128 * 1024 * 1024,
                max_foma_payload_bytes: 128 * 1024 * 1024,
                max_meta_bytes: 64 * 1024 * 1024,
                max_screen_bytes: 128 * 1024 * 1024,
                max_tier0_bytes: 2 * 1024 * 1024,
                max_training_bytes: 16 * 1024 * 1024,
                max_morphlm_bytes: 16 * 1024 * 1024,
                max_morphlm_vocab_bytes: 8 * 1024 * 1024,
                max_speller_weights_bytes: DEFAULT_MAX_SPELLER_WEIGHTS_BYTES,
                max_total_bytes: 200 * 1024 * 1024,
            },
            max_foma_uncompressed_bytes: Some(256 * 1024 * 1024),
            max_total_unpacked_bytes: Some(384 * 1024 * 1024),
            max_foma_compression_ratio: Some(100),
            foma_ratio_floor_bytes: DEFAULT_FOMA_RATIO_FLOOR_BYTES,
            max_text_policy_bytes: DEFAULT_MAX_TEXT_POLICY_BYTES,
            require_valid_signature: false,
        }
    }

    /// Limits for untrusted `.pgpack` inputs in browser WASM (`64 MiB` total, `128 MiB` total unpacked, `80 MiB` runtime, `48 MiB` foma, `36 MiB` meta, `48 MiB` screen, `2 MiB` tier0, `8 MiB` training, `8 MiB` morphlm, `4 MiB` morphlm vocab, `256 KiB` speller weights; with `foma-gzip-check`, `80 MiB` for any unpacked section and a `100:1` ratio above `1 MiB`).
    ///
    /// Runtime and meta are about 1.5 times the published Cebuano pack, which unpacks to 53.6 MiB of runtime and 23.0 MiB of meta (#1822).
    pub const fn untrusted_wasm() -> Self {
        #[cfg(feature = "foma-gzip-check")]
        let max_foma_uncompressed_bytes = Some(80 * 1024 * 1024);
        #[cfg(not(feature = "foma-gzip-check"))]
        let max_foma_uncompressed_bytes = None;

        #[cfg(feature = "foma-gzip-check")]
        let max_foma_compression_ratio = Some(100);
        #[cfg(not(feature = "foma-gzip-check"))]
        let max_foma_compression_ratio = None;

        Self {
            version: VersionLimits {
                max_manifest_bytes: 4 * 1024 * 1024,
                max_runtime_payload_bytes: 80 * 1024 * 1024,
                max_foma_payload_bytes: 48 * 1024 * 1024,
                max_meta_bytes: 36 * 1024 * 1024,
                max_screen_bytes: 48 * 1024 * 1024,
                max_tier0_bytes: 2 * 1024 * 1024,
                max_training_bytes: 8 * 1024 * 1024,
                max_morphlm_bytes: 8 * 1024 * 1024,
                max_morphlm_vocab_bytes: 4 * 1024 * 1024,
                max_speller_weights_bytes: DEFAULT_MAX_SPELLER_WEIGHTS_BYTES,
                max_total_bytes: 64 * 1024 * 1024,
            },
            max_foma_uncompressed_bytes,
            max_total_unpacked_bytes: Some(128 * 1024 * 1024),
            max_foma_compression_ratio,
            foma_ratio_floor_bytes: DEFAULT_FOMA_RATIO_FLOOR_BYTES,
            max_text_policy_bytes: DEFAULT_MAX_TEXT_POLICY_BYTES,
            require_valid_signature: false,
        }
    }

    /// Sets whether a valid publisher signature is required when reading a pack.
    #[must_use]
    pub const fn with_require_valid_signature(mut self, require: bool) -> Self {
        self.require_valid_signature = require;
        self
    }
}

/// Container version 1's limits. `limits_for_version` is the only place a future container
/// version's limits would be added (new arm, never mutating this one -- versioned limits, not a
/// single global).
pub const V1_LIMITS: VersionLimits = VersionLimits {
    max_manifest_bytes: 16 * 1024 * 1024, // 16 MiB
    max_runtime_payload_bytes: 2_000_000_000,
    max_foma_payload_bytes: 2_000_000_000,
    max_meta_bytes: 0,
    max_screen_bytes: 0,
    max_tier0_bytes: 0,
    max_training_bytes: 0,
    max_morphlm_bytes: 0,
    max_morphlm_vocab_bytes: 0,
    max_speller_weights_bytes: 0,
    // Deliberately less than `max_runtime_payload_bytes + max_foma_payload_bytes`: a package can legally max out one section, but not both at once.
    max_total_bytes: 3_000_000_000,
};

/// Container version 2's format ceilings (callers apply stricter profiles like `untrusted_native` or `untrusted_wasm`).
pub const V2_LIMITS: VersionLimits = VersionLimits {
    max_manifest_bytes: 16 * 1024 * 1024,
    max_runtime_payload_bytes: 2_000_000_000,
    max_foma_payload_bytes: 2_000_000_000,
    max_meta_bytes: 128 * 1024 * 1024,
    max_screen_bytes: 2_000_000_000,
    max_tier0_bytes: 16 * 1024 * 1024,
    max_training_bytes: 64 * 1024 * 1024,
    max_morphlm_bytes: 32 * 1024 * 1024,
    max_morphlm_vocab_bytes: 16 * 1024 * 1024,
    max_speller_weights_bytes: DEFAULT_MAX_SPELLER_WEIGHTS_BYTES,
    max_total_bytes: 3_000_000_000,
};

/// Looks up the versioned limits for a container version. `None` for any version this build
/// doesn't understand -- callers turn that into `PgPackError::UnsupportedVersion`.
pub const fn limits_for_version(version: u32) -> Option<VersionLimits> {
    match version {
        1 => Some(V1_LIMITS),
        2 => Some(V2_LIMITS),
        _ => None,
    }
}

/// Every typed failure `read_pack` (or, for writer-side validation, `write_pack`) can return.
/// Never a panic -- malformed/hostile input always reaches one of these variants.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum PgPackError {
    #[error("container too short to contain a {expected}-byte {what} (only {available} byte(s) available)")]
    TooShort {
        what: &'static str,
        expected: usize,
        available: usize,
    },
    #[error("bad magic bytes: expected {expected:02x?}, found {found:02x?}")]
    BadMagic { expected: [u8; 8], found: [u8; 8] },
    #[error("unsupported container version {found}")]
    UnsupportedVersion { found: u32 },
    #[error("unsupported pack manifest schema version {found}")]
    UnsupportedManifestSchema { found: u32 },
    #[error("unsupported embedded FST-health schema version {found}")]
    UnsupportedHealthSchema { found: u32 },
    #[error("declared {what} length {declared} exceeds this container version's limit of {limit} byte(s)")]
    LengthExceedsLimit {
        what: &'static str,
        declared: u64,
        limit: u64,
    },
    #[error("declared total package length {declared} exceeds this container version's total limit of {limit} byte(s)")]
    TotalLengthExceedsLimit { declared: u64, limit: u64 },
    #[error("total unpacked payload length {declared} exceeds limit of {limit} byte(s)")]
    TotalUnpackedExceedsLimit { declared: u64, limit: u64 },
    #[error("declared section lengths overflow container-size arithmetic")]
    LengthOverflow,
    #[error("truncated package: declared sections need {needed} total byte(s) but only {available} byte(s) are present")]
    Truncated { needed: u64, available: u64 },
    #[error("non-canonical package: {extra} trailing byte(s) after the digest")]
    TrailingBytes { extra: u64 },
    #[error("SHA-256 digest mismatch: package content does not match its recorded structural-integrity digest (tamper detected)")]
    DigestMismatch,
    #[error("package fingerprint mismatch: the runtime and foma payloads do not match the manifest's recorded package fingerprint (they may come from different grammars)")]
    FingerprintMismatch,
    #[error("invalid pack manifest JSON: {0}")]
    ManifestJson(String),
    #[error("a valid publisher signature is required, but this package is unsigned")]
    SignatureRequired,
    #[error("a valid publisher signature is required, but signature verification failed")]
    InvalidSignature,
    #[error("uncompressed {section} exceeds limit of {limit} byte(s)")]
    UncompressedExceedsLimit { section: &'static str, limit: u64 },
    #[error("{section} gzip compression ratio ({uncompressed} / {compressed} byte(s)) exceeds maximum allowed ratio of {max_ratio}:1")]
    CompressionRatioExceedsLimit {
        section: &'static str,
        compressed: u64,
        uncompressed: u64,
        max_ratio: u32,
    },
    #[error("{section} gzip stream is corrupt or truncated: {detail}")]
    GzipCorrupt {
        section: &'static str,
        detail: String,
    },
    #[error("gzip decompression check was requested, but pg-pack was built without the `foma-gzip-check` feature")]
    GzipCheckUnavailable,
    #[error("embedded text policy length {declared} exceeds limit of {limit} byte(s)")]
    TextPolicyExceedsLimit { declared: usize, limit: usize },
    #[error("invalid container v2 section count {count} (expected 1..={max})")]
    InvalidSectionCount { count: u32, max: u32 },
    #[error("unknown container v2 section tag {tag:?}")]
    UnknownSectionTag { tag: [u8; 4] },
    #[error("duplicate container v2 section tag {tag:?}")]
    DuplicateSectionTag { tag: [u8; 4] },
    #[error("unknown container v2 section directory flags {flags:#010x}")]
    UnknownSectionFlags { flags: u32 },
    #[error("container v2 section {tag:?} does not allow directory flags {flags:#010x}")]
    SectionFlagsNotAllowed { tag: [u8; 4], flags: u32 },
    #[error("container v2 first section must be MNFT")]
    ManifestNotFirst,
    #[error("container v2 section {tag:?} offset {actual_offset} is not contiguous (expected {expected_offset})")]
    NonContiguousSection {
        tag: [u8; 4],
        expected_offset: u64,
        actual_offset: u64,
    },
    #[error("container v2 is missing required section {tag:?}")]
    MissingRequiredSection { tag: [u8; 4] },
    #[error("payload header has invalid magic: expected {expected:02x?}, found {found:02x?}")]
    BadPayloadMagic { expected: [u8; 4], found: [u8; 4] },
    #[error("unknown payload encoding byte {found}")]
    UnknownPayloadEncoding { found: u8 },
    #[error("payload header has non-zero reserved bytes {reserved:02x?}")]
    NonZeroPayloadReserved { reserved: [u8; 3] },
    #[error("payload encoding mismatch: expected {expected:?}, found {found:?}")]
    PayloadEncodingMismatch { expected: u8, found: u8 },
    #[error("payload format version mismatch: expected {expected}, found {found}")]
    PayloadVersionMismatch { expected: u32, found: u32 },
    #[error("payload type fingerprint mismatch: schema does not match this build")]
    PayloadTypeFingerprintMismatch,
}

fn validate_manifest_schema(manifest: &PackManifest) -> Result<(), PgPackError> {
    if manifest.manifest_schema_version != crate::manifest::MANIFEST_SCHEMA_VERSION {
        return Err(PgPackError::UnsupportedManifestSchema {
            found: manifest.manifest_schema_version,
        });
    }
    Ok(())
}

fn validate_health_schema(manifest: &PackManifest) -> Result<(), PgPackError> {
    if manifest.fst_health.schema_version != pg_health::health::HEALTH_SCHEMA_VERSION {
        return Err(PgPackError::UnsupportedHealthSchema {
            found: manifest.fst_health.schema_version,
        });
    }
    Ok(())
}

/// The anti-mix-across-grammars package fingerprint: one fingerprint binds both
/// payloads so they can't be mixed across grammars. Lowercase-hex SHA-256 over each payload's
/// own length prefix (u64 little-endian) followed by its bytes, runtime then foma -- so the
/// fingerprint pins each payload's exact length as well as its content, and is independent of
/// everything else in the manifest (identity, license, health, signature, ...), letting
/// `read_pack` recompute and compare it purely from the payload bytes it read.
pub fn fingerprint_hex(runtime_payload: &[u8], foma_payload: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update((runtime_payload.len() as u64).to_le_bytes());
    hasher.update(runtime_payload);
    hasher.update((foma_payload.len() as u64).to_le_bytes());
    hasher.update(foma_payload);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Anti-mix-across-grammars package fingerprint for container v2.
///
/// Matches [`fingerprint_hex`] identically when `meta_payload`, `screen_payload`, and
/// `tier0_payload` are absent/empty, and mixes length-prefixed `META` / `SCRN` / `T0AC` payloads
/// when present. Excludes `TRNG`, `MLM1`, `MLV1`, and `SWGT` so unsigned auxiliary payloads can be
/// attached, replaced, or stripped without mutating the fingerprint.
pub fn fingerprint_v2_hex(
    runtime_payload: &[u8],
    foma_payload: &[u8],
    meta_payload: Option<&[u8]>,
    screen_payload: Option<&[u8]>,
    tier0_payload: Option<&[u8]>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update((runtime_payload.len() as u64).to_le_bytes());
    hasher.update(runtime_payload);
    hasher.update((foma_payload.len() as u64).to_le_bytes());
    hasher.update(foma_payload);
    if let Some(meta) = meta_payload.filter(|b| !b.is_empty()) {
        hasher.update(TAG_META);
        hasher.update((meta.len() as u64).to_le_bytes());
        hasher.update(meta);
    }
    if let Some(screen) = screen_payload {
        hasher.update(TAG_SCRN);
        hasher.update((screen.len() as u64).to_le_bytes());
        hasher.update(screen);
    }
    if let Some(tier0) = tier0_payload {
        hasher.update(TAG_T0AC);
        hasher.update((tier0.len() as u64).to_le_bytes());
        hasher.update(tier0);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn check_section_limit(what: &'static str, declared: u64, limit: u64) -> Result<(), PgPackError> {
    if declared > limit {
        return Err(PgPackError::LengthExceedsLimit {
            what,
            declared,
            limit,
        });
    }
    Ok(())
}

/// Writes a container v2 `.pgpack` holding `MNFT`, `RUNT`, and (if non-empty) `FOMA`.
pub fn write_pack(
    manifest: &PackManifest,
    runtime_payload: &[u8],
    foma_payload: &[u8],
) -> Result<Vec<u8>, PgPackError> {
    write_pack_v2(
        manifest,
        &PackV2Sections::minimal(runtime_payload, foma_payload),
    )
}

/// Writes a legacy container v1 `.pgpack` (kept for backward-compatibility tests of the v1 reader).
pub fn write_pack_v1(
    manifest: &PackManifest,
    runtime_payload: &[u8],
    foma_payload: &[u8],
) -> Result<Vec<u8>, PgPackError> {
    let limits = limits_for_version(CONTAINER_VERSION_V1)
        .expect("CONTAINER_VERSION_V1 must always have limits registered for itself");

    validate_manifest_schema(manifest)?;
    validate_health_schema(manifest)?;
    let expected_fingerprint = fingerprint_hex(runtime_payload, foma_payload);
    if manifest.package_fingerprint != expected_fingerprint {
        return Err(PgPackError::FingerprintMismatch);
    }

    let manifest_json = manifest.to_canonical_json();
    let manifest_bytes = manifest_json.as_bytes();

    let manifest_len = manifest_bytes.len() as u64;
    let runtime_len = runtime_payload.len() as u64;
    let foma_len = foma_payload.len() as u64;
    check_section_limit("manifest", manifest_len, limits.max_manifest_bytes)?;
    check_section_limit(
        "runtime payload",
        runtime_len,
        limits.max_runtime_payload_bytes,
    )?;
    check_section_limit("foma payload", foma_len, limits.max_foma_payload_bytes)?;

    let total = (HEADER_LEN as u64)
        .checked_add(manifest_len)
        .and_then(|t| t.checked_add(runtime_len))
        .and_then(|t| t.checked_add(foma_len))
        .and_then(|t| t.checked_add(DIGEST_LEN as u64))
        .ok_or(PgPackError::LengthOverflow)?;
    if total > limits.max_total_bytes {
        return Err(PgPackError::TotalLengthExceedsLimit {
            declared: total,
            limit: limits.max_total_bytes,
        });
    }

    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&CONTAINER_VERSION_V1.to_le_bytes());
    out.extend_from_slice(&manifest_len.to_le_bytes());
    out.extend_from_slice(&runtime_len.to_le_bytes());
    out.extend_from_slice(&foma_len.to_le_bytes());
    out.extend_from_slice(manifest_bytes);
    out.extend_from_slice(runtime_payload);
    out.extend_from_slice(foma_payload);

    let digest = Sha256::digest(&out);
    out.extend_from_slice(&digest);

    Ok(out)
}

/// The result of a successful `read_pack` call: the parsed manifest, section payloads,
/// container version, and derived signature state.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadPack {
    pub manifest: PackManifest,
    pub container_version: u32,
    pub runtime_payload: Vec<u8>,
    pub runtime_flags: u32,
    pub foma_payload: Vec<u8>,
    pub meta_payload: Option<Vec<u8>>,
    pub meta_flags: u32,
    pub screen_payload: Option<Vec<u8>>,
    pub screen_flags: u32,
    pub tier0_payload: Option<Vec<u8>>,
    pub training_payload: Option<Vec<u8>>,
    pub morphlm_payload: Option<Vec<u8>>,
    pub morphlm_vocab_payload: Option<Vec<u8>>,
    pub speller_weights_payload: Option<Vec<u8>>,
    /// See `crate::signature::SignatureState`'s own doc: reported for the caller's information
    /// only. **Never used by this function to decide whether to return `Ok`** -- an `Invalid`
    /// signature state is returned inside a successful `ReadPack`, exactly like `Valid` and
    /// `Unsigned` are: signature state NEVER controls analysis.
    pub signature_state: SignatureState,
    /// Sum of unpacked byte sizes across all sections in the pack.
    pub total_unpacked_bytes: u64,
}

pub(crate) fn add_unpacked_checked(
    total: u64,
    add: u64,
    max_total_unpacked: Option<u64>,
) -> Result<u64, PgPackError> {
    let next = total.checked_add(add).ok_or(PgPackError::LengthOverflow)?;
    if let Some(limit) = max_total_unpacked {
        if next > limit {
            return Err(PgPackError::TotalUnpackedExceedsLimit {
                declared: next,
                limit,
            });
        }
    }
    Ok(next)
}

#[cfg(feature = "foma-gzip-check")]
pub(crate) fn check_gzip_stream_limits(
    what: &'static str,
    gz_bytes: &[u8],
    max_uncompressed: Option<u64>,
    max_ratio: Option<u32>,
    ratio_floor: u64,
    total_so_far: u64,
    max_total_unpacked: Option<u64>,
) -> Result<u64, PgPackError> {
    use std::io::Read;

    let compressed = gz_bytes.len() as u64;
    let section_take = max_uncompressed.map_or(u64::MAX, |limit| limit.saturating_add(1));
    let total_take = max_total_unpacked.map_or(u64::MAX, |limit| {
        limit.saturating_sub(total_so_far).saturating_add(1)
    });
    let take_limit = section_take.min(total_take);
    let mut decoder = flate2::read::MultiGzDecoder::new(gz_bytes).take(take_limit);
    let mut buf = [0u8; 8192];
    let mut uncompressed: u64 = 0;

    loop {
        match decoder.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                uncompressed = uncompressed
                    .checked_add(n as u64)
                    .ok_or(PgPackError::LengthOverflow)?;
                if let Some(limit) = max_uncompressed {
                    if uncompressed > limit {
                        return Err(PgPackError::UncompressedExceedsLimit {
                            section: what,
                            limit,
                        });
                    }
                }
                if let Some(limit) = max_total_unpacked {
                    let total = total_so_far
                        .checked_add(uncompressed)
                        .ok_or(PgPackError::LengthOverflow)?;
                    if total > limit {
                        return Err(PgPackError::TotalUnpackedExceedsLimit {
                            declared: total,
                            limit,
                        });
                    }
                }
                if let Some(max_ratio) = max_ratio {
                    if uncompressed >= ratio_floor
                        && uncompressed > compressed.saturating_mul(u64::from(max_ratio))
                    {
                        return Err(PgPackError::CompressionRatioExceedsLimit {
                            section: what,
                            compressed,
                            uncompressed,
                            max_ratio,
                        });
                    }
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => {
                return Err(PgPackError::GzipCorrupt {
                    section: what,
                    detail: err.to_string(),
                })
            }
        }
    }

    Ok(uncompressed)
}

#[cfg(not(feature = "foma-gzip-check"))]
pub(crate) fn check_gzip_stream_limits(
    _what: &'static str,
    _gz_bytes: &[u8],
    _max_uncompressed: Option<u64>,
    _max_ratio: Option<u32>,
    _ratio_floor: u64,
    _total_so_far: u64,
    _max_total_unpacked: Option<u64>,
) -> Result<u64, PgPackError> {
    Err(PgPackError::GzipCheckUnavailable)
}

fn check_foma_gzip_limits(
    foma_bytes: &[u8],
    limits: &PackLimits,
    total_so_far: u64,
) -> Result<u64, PgPackError> {
    check_gzip_stream_limits(
        "foma payload",
        foma_bytes,
        limits.max_foma_uncompressed_bytes,
        limits.max_foma_compression_ratio,
        limits.foma_ratio_floor_bytes,
        total_so_far,
        limits.max_total_unpacked_bytes,
    )
}

/// Reads and fully validates a `.pgpack` container (v1 or v2) from `bytes` using `PackLimits::trusted_v2()`.
///
/// See `read_pack_with_limits` for validation ordering and signature behavior.
pub fn read_pack(bytes: &[u8]) -> Result<ReadPack, PgPackError> {
    read_pack_with_limits(bytes, PackLimits::trusted_v2())
}

/// Reads and fully validates a `.pgpack` container (v1 or v2) from `bytes` under caller-supplied `limits`.
///
/// # Validation order (validate-before-allocate)
/// Every check up to and including the SHA-256 structural-integrity digest uses only fixed-offset
/// reads and (already-length-checked) slices of `bytes` -- **zero heap allocation** occurs before
/// that point.
///
/// # Signature policy
/// When `limits.require_valid_signature` is `false`, `SignatureState` is reported for the caller's
/// information only and never fails the read. When `true`, unsigned packs fail with
/// `PgPackError::SignatureRequired` and invalid signatures fail with `PgPackError::InvalidSignature`.
pub fn read_pack_with_limits(bytes: &[u8], limits: PackLimits) -> Result<ReadPack, PgPackError> {
    if bytes.len() < MAGIC_LEN + VERSION_LEN {
        return Err(PgPackError::TooShort {
            what: "container header",
            expected: MAGIC_LEN + VERSION_LEN,
            available: bytes.len(),
        });
    }

    let magic: [u8; 8] = bytes[0..MAGIC_LEN].try_into().unwrap();
    if magic != MAGIC {
        return Err(PgPackError::BadMagic {
            expected: MAGIC,
            found: magic,
        });
    }

    let version = u32::from_le_bytes(
        bytes[MAGIC_LEN..MAGIC_LEN + VERSION_LEN]
            .try_into()
            .unwrap(),
    );
    match version {
        1 => read_pack_v1(bytes, limits),
        2 => v2::read_pack_v2(bytes, limits),
        _ => Err(PgPackError::UnsupportedVersion { found: version }),
    }
}

fn read_pack_v1(bytes: &[u8], limits: PackLimits) -> Result<ReadPack, PgPackError> {
    // Fixed-size header reads only; no length-dependent slicing yet.
    if bytes.len() < HEADER_LEN {
        return Err(PgPackError::TooShort {
            what: "container header",
            expected: HEADER_LEN,
            available: bytes.len(),
        });
    }
    let version = 1u32;
    let version_limits =
        limits_for_version(version).ok_or(PgPackError::UnsupportedVersion { found: version })?;

    let mut pos = MAGIC_LEN + VERSION_LEN;
    let read_len_field = |bytes: &[u8], pos: usize| -> u64 {
        u64::from_le_bytes(bytes[pos..pos + LEN_FIELD_SIZE].try_into().unwrap())
    };
    let manifest_len = read_len_field(bytes, pos);
    pos += LEN_FIELD_SIZE;
    let runtime_len = read_len_field(bytes, pos);
    pos += LEN_FIELD_SIZE;
    let foma_len = read_len_field(bytes, pos);
    pos += LEN_FIELD_SIZE;
    debug_assert_eq!(pos, HEADER_LEN);

    let max_manifest = limits
        .version
        .max_manifest_bytes
        .min(version_limits.max_manifest_bytes);
    let max_runtime = limits
        .version
        .max_runtime_payload_bytes
        .min(version_limits.max_runtime_payload_bytes);
    let max_foma = limits
        .version
        .max_foma_payload_bytes
        .min(version_limits.max_foma_payload_bytes);
    let max_total = limits
        .version
        .max_total_bytes
        .min(version_limits.max_total_bytes);

    // Every declared length validated against effective limits before any allocation.
    check_section_limit("manifest", manifest_len, max_manifest)?;
    check_section_limit("runtime payload", runtime_len, max_runtime)?;
    check_section_limit("foma payload", foma_len, max_foma)?;

    let needed = (HEADER_LEN as u64)
        .checked_add(manifest_len)
        .and_then(|t| t.checked_add(runtime_len))
        .and_then(|t| t.checked_add(foma_len))
        .and_then(|t| t.checked_add(DIGEST_LEN as u64))
        .ok_or(PgPackError::LengthOverflow)?;
    if needed > max_total {
        return Err(PgPackError::TotalLengthExceedsLimit {
            declared: needed,
            limit: max_total,
        });
    }

    let available = bytes.len() as u64;
    if needed > available {
        return Err(PgPackError::Truncated { needed, available });
    }
    if needed < available {
        return Err(PgPackError::TrailingBytes {
            extra: available - needed,
        });
    }

    // Bounds checked against `available` and `max_total`, so usize conversions and slices cannot panic.
    let manifest_len = manifest_len as usize;
    let runtime_len = runtime_len as usize;
    let foma_len = foma_len as usize;

    let manifest_bytes = &bytes[pos..pos + manifest_len];
    pos += manifest_len;
    let runtime_bytes = &bytes[pos..pos + runtime_len];
    pos += runtime_len;
    let foma_bytes = &bytes[pos..pos + foma_len];
    pos += foma_len;
    let digest_bytes = &bytes[pos..pos + DIGEST_LEN];
    pos += DIGEST_LEN;
    debug_assert_eq!(pos, bytes.len());

    // Sum non-gzipped section sizes before digest/parse/decompression.
    let foma_gzip_check = foma_bytes.starts_with(&GZIP_MAGIC)
        && (limits.max_foma_uncompressed_bytes.is_some()
            || limits.max_foma_compression_ratio.is_some()
            || (cfg!(feature = "foma-gzip-check") && limits.max_total_unpacked_bytes.is_some()));
    let mut total_unpacked =
        add_unpacked_checked(0, manifest_len as u64, limits.max_total_unpacked_bytes)?;
    total_unpacked = add_unpacked_checked(
        total_unpacked,
        runtime_len as u64,
        limits.max_total_unpacked_bytes,
    )?;
    if !foma_gzip_check {
        total_unpacked = add_unpacked_checked(
            total_unpacked,
            foma_len as u64,
            limits.max_total_unpacked_bytes,
        )?;
    }

    // Structural-integrity digest over borrowed bytes before any heap allocation.
    let computed_digest = Sha256::digest(&bytes[0..bytes.len() - DIGEST_LEN]);
    if computed_digest.as_slice() != digest_bytes {
        return Err(PgPackError::DigestMismatch);
    }

    let manifest_str = std::str::from_utf8(manifest_bytes)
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

    // Anti-mix-across-grammars check before copying payloads or decompressing foma bytes.
    if manifest.package_fingerprint != fingerprint_hex(runtime_bytes, foma_bytes) {
        return Err(PgPackError::FingerprintMismatch);
    }

    let signature_state = match &manifest.signature {
        None => SignatureState::Unsigned,
        Some(block) => {
            let manifest_no_sig_json = manifest.without_signature().to_canonical_json();
            let message = signature::domain_separated_signed_bytes(
                version,
                manifest_no_sig_json.as_bytes(),
                runtime_bytes,
                foma_bytes,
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

    let runtime_payload = runtime_bytes.to_vec();
    let foma_payload = foma_bytes.to_vec();

    Ok(ReadPack {
        manifest,
        container_version: 1,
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
        signature_state,
        total_unpacked_bytes: total_unpacked,
    })
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod v2_tests;
