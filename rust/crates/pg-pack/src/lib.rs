//! `pg-pack`: the `.pgpack` PanGloss Language Pack container format.
//!
//! # What this crate is
//! The self-contained analysis artifact format: fixed PanGloss magic bytes, an integer container
//! version, a length-prefixed canonical JSON **pack manifest** (`manifest::PackManifest`), a
//! length-prefixed Rust-HermitCrab runtime payload, a length-prefixed existing-foma binary payload
//! (opaque, unchanged encoding — see `format`'s module doc), and a trailing SHA-256 digest. See
//! `format` for the exact byte layout, `format::write_pack`/`format::read_pack` for the
//! writer/reader, and `manifest::PackManifest` for every field the manifest carries: the
//! required-runtime-feature set (`compat::RequiredRuntimeFeatures`), the
//! FST-health admission (`pg_health::health::HealthReport`, reused verbatim, never redefined), an optional license
//! declaration (`license::LicenseDeclaration`), and an optional Ed25519 publisher signature
//! (`signature::SignatureBlock`) whose state (`signature::SignatureState`) is reported but
//! never gates a read.
//!
//! # Placement (why a new crate, not an extension of `pg-snapshot`)
//! `pg-snapshot` is the **pre-compile** interchange format: "the interchange contract between
//! `pg-fwdata` ... and `pg_grammar::compile`" (see that crate's own module doc) — a plain JSON
//! serialization of *project source data* with no notion of a compiled FST, a runtime payload, a
//! health report, or a signature. `.pgpack` is the opposite end of the pipeline: a **post-compile**
//! distributable artifact bundling two opaque compiled-payload blobs plus provenance/compatibility
//! metadata about that compilation. Extending `pg-snapshot` would conflate two different artifacts
//! that serve different consumers (`pg-fwdata`→`pg_grammar::compile` vs. a distributed Language
//! Pack loaded by a Runtime) and would force a dependency edge from `pg-snapshot` onto
//! `pg_health::health` (needed to reuse `HealthReport`) that `pg-snapshot` — deliberately one of
//! the most upstream, dependency-light crates in this workspace (only `serde`/`serde_json`/
//! `thiserror` today) — has no other reason to carry. This crate depends on `pg-health` rather
//! than `pg-foma` itself: `pg-health` is the plain-data subset of the compiler's report
//! vocabulary with no `foma`/construction machinery in its own graph, which is what keeps this
//! crate (and, through it, the Runtime) out of the compiler's wasm32 build graph — see
//! `pg-wasm/tests/wasm_excludes_compiler.rs`.
#![forbid(unsafe_code)]

pub mod compat;
pub mod format;
pub mod license;
pub mod manifest;
pub mod payload;
pub mod signature;
pub mod tier0;

pub use compat::{ProvidedRuntimeFeatures, RequiredRuntimeFeatures};
pub use format::{
    fingerprint_hex, fingerprint_v2_hex, limits_for_version, read_pack, read_pack_with_limits,
    replace_morphlm_section_v2, replace_morphlm_vocab_section_v2,
    replace_speller_weights_section_v2, replace_training_section_v2, write_pack, write_pack_v1,
    write_pack_v2, PackLimits, PackV2Sections, PgPackError, ReadPack, VersionLimits,
    CONTAINER_VERSION, CONTAINER_VERSION_V1, DEFAULT_FOMA_RATIO_FLOOR_BYTES,
    DEFAULT_MAX_SPELLER_WEIGHTS_BYTES, DEFAULT_MAX_TEXT_POLICY_BYTES, KNOWN_SECTION_FLAGS, MAGIC,
    MAX_SECTIONS_V2, SECTION_DIR_ENTRY_LEN, SECTION_FLAG_GZIP, TAG_FOMA, TAG_META, TAG_MLM1,
    TAG_MLV1, TAG_MNFT, TAG_RUNT, TAG_SCRN, TAG_SWGT, TAG_T0AC, TAG_TRNG, V2_HEADER_PREFIX_LEN,
};
pub use license::{LicenseClass, LicenseDeclaration};
pub use manifest::{
    backend_assessments, BackendAdviceReference, BackendAssessment, BackendCostEvidence,
    PackManifest, MANIFEST_SCHEMA_VERSION,
};
pub use payload::{
    decode_payload_header, encode_payload_header, type_fingerprint, validate_payload_header,
    wrap_payload, PayloadEncoding, PayloadHeader, PAYLOAD_HEADER_LEN, PAYLOAD_HEADER_MAGIC,
};
pub use signature::{sign, verify, SignatureBlock, SignatureState};
pub use tier0::{Tier0AcceptedList, Tier0Error, MAX_TIER0_WORDS};
