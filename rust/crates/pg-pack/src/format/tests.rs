use super::*;
use crate::compat::RequiredRuntimeFeatures;
use pg_health::health::HealthReport;

fn synthetic_manifest_for(runtime_payload: &[u8], foma_payload: &[u8]) -> PackManifest {
    PackManifest {
        manifest_schema_version: crate::manifest::MANIFEST_SCHEMA_VERSION,
        grammar_id: "synthetic-stress-grammar".to_string(),
        package_fingerprint: fingerprint_hex(runtime_payload, foma_payload),
        required_runtime_features: RequiredRuntimeFeatures {
            payload_format_version: 1,
            runtime_operations: vec!["synthetic.reduplication.peel".to_string()],
            foma_feature_level: 1,
            hc_port_semver: (1, 0, 0),
            extensions: vec![],
        },
        fst_health: HealthReport::new(vec![]),
        backend_assessments: vec![],
        license: None,
        created_by: "synthetic-test-builder".to_string(),
        created_at: "2026-07-24T00:00:00Z".to_string(),
        text_policy: None,
        signature: None,
    }
}

const SYNTHETIC_RUNTIME_PAYLOAD: &[u8] = b"synthetic-rust-hermitcrab-runtime-payload-bytes";
const SYNTHETIC_FOMA_PAYLOAD: &[u8] = b"synthetic-opaque-foma-binary-memory-payload-bytes";

// --- Round trip ---

#[test]
fn round_trip_write_then_read_is_identical() {
    let manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    let bytes =
        write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD).unwrap();
    let read = read_pack(&bytes).unwrap();
    assert_eq!(read.container_version, 1);
    assert_eq!(read.manifest, manifest);
    assert_eq!(read.runtime_payload, SYNTHETIC_RUNTIME_PAYLOAD);
    assert_eq!(read.foma_payload, SYNTHETIC_FOMA_PAYLOAD);
    assert_eq!(read.signature_state, SignatureState::Unsigned);
}

#[test]
fn write_pack_rejects_stale_manifest_schema() {
    let mut manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    manifest.manifest_schema_version = 5;

    let error = write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD)
        .expect_err("stale manifest schema must not be written");
    assert_eq!(error, PgPackError::UnsupportedManifestSchema { found: 5 });
}

#[test]
fn read_pack_rejects_stale_manifest_schema() {
    let manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    let mut bytes =
        write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD).unwrap();

    let mut stale_value: serde_json::Value =
        serde_json::from_str(&manifest.to_canonical_json()).expect("valid manifest JSON");
    stale_value["manifest_schema_version"] = serde_json::json!(5);
    let stale_json = serde_json::to_string_pretty(&stale_value)
        .expect("stale manifest JSON serialization must succeed");
    let current_json_len = manifest.to_canonical_json().len();
    assert_eq!(
        stale_json.len(),
        current_json_len,
        "schema v5 and v8 fixtures must retain the same framed manifest length"
    );

    bytes[HEADER_LEN..HEADER_LEN + stale_json.len()].copy_from_slice(stale_json.as_bytes());
    let digest_offset = bytes.len() - DIGEST_LEN;
    let digest = Sha256::digest(&bytes[..digest_offset]);
    bytes[digest_offset..].copy_from_slice(&digest);

    let error = read_pack(&bytes).expect_err("stale manifest schema must not be read");
    assert_eq!(error, PgPackError::UnsupportedManifestSchema { found: 5 });
}

#[test]
fn write_pack_rejects_stale_embedded_health_schema() {
    let mut manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    manifest.fst_health.schema_version = 6;

    let error = write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD)
        .expect_err("manifest v8 with stale embedded health schema v6 must not be written");
    assert_eq!(error, PgPackError::UnsupportedHealthSchema { found: 6 });
}

#[test]
fn read_pack_rejects_manifest_v8_with_stale_embedded_health_schema_v6() {
    let manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    let mut bytes =
        write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD).unwrap();

    let mut stale_value: serde_json::Value =
        serde_json::from_str(&manifest.to_canonical_json()).expect("valid manifest JSON");
    stale_value["fst_health"]["schemaVersion"] = serde_json::json!(6);
    let stale_json = serde_json::to_string_pretty(&stale_value)
        .expect("stale health JSON serialization must succeed");
    let current_json_len = manifest.to_canonical_json().len();
    bytes.splice(
        HEADER_LEN..HEADER_LEN + current_json_len,
        stale_json.bytes(),
    );
    bytes[MAGIC_LEN + VERSION_LEN..MAGIC_LEN + VERSION_LEN + LEN_FIELD_SIZE]
        .copy_from_slice(&(stale_json.len() as u64).to_le_bytes());
    let digest_offset = bytes.len() - DIGEST_LEN;
    let digest = Sha256::digest(&bytes[..digest_offset]);
    bytes[digest_offset..].copy_from_slice(&digest);

    let error = read_pack(&bytes)
        .expect_err("manifest v8 with stale embedded health schema v6 must not be read");
    assert_eq!(error, PgPackError::UnsupportedHealthSchema { found: 6 });
}

#[test]
fn round_trip_with_signed_manifest() {
    let mut manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    let manifest_no_sig_json = manifest.to_canonical_json();
    let message = signature::domain_separated_signed_bytes(
        CONTAINER_VERSION_V1,
        manifest_no_sig_json.as_bytes(),
        SYNTHETIC_RUNTIME_PAYLOAD,
        SYNTHETIC_FOMA_PAYLOAD,
    );
    let seed = [3u8; 32];
    manifest.signature = Some(signature::sign(
        &seed,
        &message,
        Some("synthetic-key".to_string()),
    ));

    let bytes =
        write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD).unwrap();
    let read = read_pack(&bytes).unwrap();
    assert_eq!(read.signature_state, SignatureState::Valid);
    assert_eq!(read.manifest, manifest);
}

// --- Bad magic / bad version ---

#[test]
fn rejects_bad_magic() {
    let manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    let mut bytes =
        write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD).unwrap();
    bytes[0] = b'X';
    let err = read_pack(&bytes).unwrap_err();
    assert!(matches!(err, PgPackError::BadMagic { .. }));
}

#[test]
fn rejects_unsupported_version() {
    let manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    let mut bytes =
        write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD).unwrap();
    bytes[MAGIC_LEN..MAGIC_LEN + VERSION_LEN].copy_from_slice(&999u32.to_le_bytes());
    // Version is read before the digest, so this is detected without needing a valid digest.
    let err = read_pack(&bytes).unwrap_err();
    assert!(matches!(
        err,
        PgPackError::UnsupportedVersion { found: 999 }
    ));
}

// --- Length exceeding the versioned limit, checked BEFORE allocation ---

#[test]
fn rejects_manifest_length_exceeding_versioned_limit_before_allocating() {
    let manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    let mut bytes =
        write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD).unwrap();
    // Overwrite the declared length far beyond V1_LIMITS while leaving the buffer short, so an allocate-before-validate bug would panic instead of returning a clean typed error.
    let huge = V1_LIMITS.max_manifest_bytes + 1;
    bytes[MAGIC_LEN + VERSION_LEN..MAGIC_LEN + VERSION_LEN + LEN_FIELD_SIZE]
        .copy_from_slice(&huge.to_le_bytes());
    let err = read_pack(&bytes).unwrap_err();
    assert_eq!(
        err,
        PgPackError::LengthExceedsLimit {
            what: "manifest",
            declared: huge,
            limit: V1_LIMITS.max_manifest_bytes,
        }
    );
}

#[test]
fn rejects_runtime_payload_length_exceeding_versioned_limit() {
    let manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    let mut bytes =
        write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD).unwrap();
    let huge = V1_LIMITS.max_runtime_payload_bytes + 1;
    let offset = MAGIC_LEN + VERSION_LEN + LEN_FIELD_SIZE;
    bytes[offset..offset + LEN_FIELD_SIZE].copy_from_slice(&huge.to_le_bytes());
    let err = read_pack(&bytes).unwrap_err();
    assert_eq!(
        err,
        PgPackError::LengthExceedsLimit {
            what: "runtime payload",
            declared: huge,
            limit: V1_LIMITS.max_runtime_payload_bytes,
        }
    );
}

#[test]
fn rejects_total_length_exceeding_versioned_total_limit_without_exceeding_any_single_section() {
    let manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    let mut bytes =
        write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD).unwrap();
    // Each individual declared length stays within its own per-section limit, but their sum exceeds the total-package limit.
    let big_runtime = V1_LIMITS.max_runtime_payload_bytes;
    let big_foma = V1_LIMITS.max_foma_payload_bytes;
    assert!(big_runtime + big_foma > V1_LIMITS.max_total_bytes);
    let runtime_offset = MAGIC_LEN + VERSION_LEN + LEN_FIELD_SIZE;
    bytes[runtime_offset..runtime_offset + LEN_FIELD_SIZE]
        .copy_from_slice(&big_runtime.to_le_bytes());
    let foma_offset = runtime_offset + LEN_FIELD_SIZE;
    bytes[foma_offset..foma_offset + LEN_FIELD_SIZE].copy_from_slice(&big_foma.to_le_bytes());
    let err = read_pack(&bytes).unwrap_err();
    assert!(matches!(err, PgPackError::TotalLengthExceedsLimit { .. }));
}

// --- Truncated payload ---

#[test]
fn rejects_truncated_payload() {
    let manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    let bytes =
        write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD).unwrap();
    let truncated = &bytes[..bytes.len() - 10];
    let err = read_pack(truncated).unwrap_err();
    assert!(matches!(err, PgPackError::Truncated { .. }));
}

#[test]
fn rejects_container_shorter_than_fixed_header() {
    let err = read_pack(&[1, 2, 3]).unwrap_err();
    assert!(matches!(err, PgPackError::TooShort { .. }));
}

#[test]
fn rejects_trailing_bytes() {
    let manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    let mut bytes =
        write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD).unwrap();
    bytes.push(0xFF);
    let err = read_pack(&bytes).unwrap_err();
    assert!(matches!(err, PgPackError::TrailingBytes { extra: 1 }));
}

// --- Tamper: SHA-256 digest mismatch ---

#[test]
fn rejects_tampered_content_via_digest_mismatch() {
    let manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    let mut bytes =
        write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD).unwrap();
    // Flip a byte inside the runtime payload without touching any length prefix or the digest.
    let header_and_manifest = HEADER_LEN + manifest.to_canonical_json().len();
    bytes[header_and_manifest] ^= 0xFF;
    let err = read_pack(&bytes).unwrap_err();
    assert_eq!(err, PgPackError::DigestMismatch);
}

// --- Fingerprint mismatch: payloads swapped across "grammars" while the manifest is untouched ---

#[test]
fn rejects_mismatched_fingerprint_when_payloads_are_swapped() {
    let manifest_a = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    // Constructed directly, bypassing `write_pack`'s own fingerprint check, to prove `read_pack` itself catches payloads mixed across grammars.
    let other_foma_payload: &[u8] = b"synthetic-different-grammar-foma-payload";
    let manifest_json = manifest_a.to_canonical_json();
    let mut out = Vec::new();
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&CONTAINER_VERSION_V1.to_le_bytes());
    out.extend_from_slice(&(manifest_json.len() as u64).to_le_bytes());
    out.extend_from_slice(&(SYNTHETIC_RUNTIME_PAYLOAD.len() as u64).to_le_bytes());
    out.extend_from_slice(&(other_foma_payload.len() as u64).to_le_bytes());
    out.extend_from_slice(manifest_json.as_bytes());
    out.extend_from_slice(SYNTHETIC_RUNTIME_PAYLOAD);
    out.extend_from_slice(other_foma_payload);
    let digest = Sha256::digest(&out);
    out.extend_from_slice(&digest);

    // The whole-file digest is freshly recomputed over the swapped content, so only the fingerprint check catches the mismatch.
    let err = read_pack(&out).unwrap_err();
    assert_eq!(err, PgPackError::FingerprintMismatch);
}

#[test]
fn write_pack_rejects_caller_supplied_manifest_with_wrong_fingerprint() {
    let mut manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    manifest.package_fingerprint = "0".repeat(64);
    let err =
        write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD).unwrap_err();
    assert_eq!(err, PgPackError::FingerprintMismatch);
}

// --- Signature state: unsigned / valid / invalid, and invalid never blocks the read ---

#[test]
fn unsigned_pack_reports_unsigned_and_reads_successfully() {
    let manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    let bytes =
        write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD).unwrap();
    let read = read_pack(&bytes).unwrap();
    assert_eq!(read.signature_state, SignatureState::Unsigned);
}

#[test]
fn invalidly_signed_pack_still_reads_successfully_and_reports_invalid() {
    let mut manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    // Sign with one key, then swap in a different key's public key, so verification fails.
    let manifest_no_sig_json = manifest.to_canonical_json();
    let message = signature::domain_separated_signed_bytes(
        CONTAINER_VERSION_V1,
        manifest_no_sig_json.as_bytes(),
        SYNTHETIC_RUNTIME_PAYLOAD,
        SYNTHETIC_FOMA_PAYLOAD,
    );
    let signing_seed = [3u8; 32];
    let mut block = signature::sign(&signing_seed, &message, None);
    let other_seed = [5u8; 32];
    let other_block = signature::sign(&other_seed, &message, None);
    block.public_key_hex = other_block.public_key_hex;
    manifest.signature = Some(block);

    let bytes =
        write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD).unwrap();
    // Must NOT be an Err: an invalid signature never blocks reading/analysis.
    let read = read_pack(&bytes).expect("an invalid signature must not block reading");
    assert_eq!(read.signature_state, SignatureState::Invalid);
    assert_eq!(read.runtime_payload, SYNTHETIC_RUNTIME_PAYLOAD);
    assert_eq!(read.foma_payload, SYNTHETIC_FOMA_PAYLOAD);
}

#[test]
fn validly_signed_pack_reads_successfully_and_reports_valid() {
    let mut manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    let manifest_no_sig_json = manifest.to_canonical_json();
    let message = signature::domain_separated_signed_bytes(
        CONTAINER_VERSION_V1,
        manifest_no_sig_json.as_bytes(),
        SYNTHETIC_RUNTIME_PAYLOAD,
        SYNTHETIC_FOMA_PAYLOAD,
    );
    let seed = [11u8; 32];
    manifest.signature = Some(signature::sign(&seed, &message, None));

    let bytes =
        write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD).unwrap();
    let read = read_pack(&bytes).expect("a validly signed pack must read successfully");
    assert_eq!(read.signature_state, SignatureState::Valid);
}

// --- Untrusted limits & adversarial hostile-pack checks ---

#[cfg(feature = "foma-gzip-check")]
fn gzip_compress(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

fn synthetic_rich_manifest_for(runtime_payload: &[u8], foma_payload: &[u8]) -> PackManifest {
    use crate::license::{LicenseClass, LicenseDeclaration};
    use crate::manifest::{BackendAdviceReference, BackendAssessment, BackendCostEvidence};
    use pg_health::advice::RemedyEffort;
    use pg_health::health::{Metric, MetricValue, ValueProvenance};

    let mut manifest = synthetic_manifest_for(runtime_payload, foma_payload);
    manifest.license = Some(LicenseDeclaration {
        class: LicenseClass::Namespaced {
            namespace: "synthetic.ns".to_string(),
        },
        identifier: Some("synthetic-id".to_string()),
        text_or_reference: None,
        publisher: None,
    });
    manifest.backend_assessments = vec![BackendAssessment {
        backend: "synthetic-backend".to_string(),
        decision: "admit".to_string(),
        status: "accepted".to_string(),
        findings: vec![],
        failed_predicates: vec![],
        shapes: vec!["synthetic.shape".to_string()],
        cost_evidence: vec![BackendCostEvidence {
            metric: Metric::PayloadBytes,
            value: MetricValue::Bytes(64),
            threshold: None,
            provenance: ValueProvenance::Observed,
        }],
        advice_references: vec![BackendAdviceReference {
            shape_key: "synthetic.shape".to_string(),
            remedy_key: "synthetic.remedy".to_string(),
            effort: RemedyEffort::Easy,
        }],
        status_detail: None,
    }];
    let manifest_no_sig_json = manifest.to_canonical_json();
    let message = signature::domain_separated_signed_bytes(
        CONTAINER_VERSION_V1,
        manifest_no_sig_json.as_bytes(),
        runtime_payload,
        foma_payload,
    );
    manifest.signature = Some(signature::sign(&[13u8; 32], &message, None));
    manifest
}

#[test]
fn read_pack_with_limits_rejects_oversized_sections_under_untrusted_presets() {
    let manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    let base = write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD).unwrap();

    for (limits, label) in [
        (PackLimits::untrusted_native(), "untrusted_native"),
        (PackLimits::untrusted_wasm(), "untrusted_wasm"),
    ] {
        // Declared manifest length over 4 MiB fails before allocation on a small buffer.
        let mut bad_manifest = base.clone();
        let over_manifest = limits.version.max_manifest_bytes + 1;
        bad_manifest[MAGIC_LEN + VERSION_LEN..MAGIC_LEN + VERSION_LEN + LEN_FIELD_SIZE]
            .copy_from_slice(&over_manifest.to_le_bytes());
        assert_eq!(
            read_pack_with_limits(&bad_manifest, limits),
            Err(PgPackError::LengthExceedsLimit {
                what: "manifest",
                declared: over_manifest,
                limit: limits.version.max_manifest_bytes,
            }),
            "{label}: manifest limit"
        );

        // Declared runtime payload length over preset ceiling fails before allocation.
        let mut bad_runtime = base.clone();
        let over_runtime = limits.version.max_runtime_payload_bytes + 1;
        let runtime_off = MAGIC_LEN + VERSION_LEN + LEN_FIELD_SIZE;
        bad_runtime[runtime_off..runtime_off + LEN_FIELD_SIZE]
            .copy_from_slice(&over_runtime.to_le_bytes());
        assert_eq!(
            read_pack_with_limits(&bad_runtime, limits),
            Err(PgPackError::LengthExceedsLimit {
                what: "runtime payload",
                declared: over_runtime,
                limit: limits.version.max_runtime_payload_bytes,
            }),
            "{label}: runtime limit"
        );

        // Declared foma payload length over preset ceiling fails before allocation.
        let mut bad_foma = base.clone();
        let over_foma = limits.version.max_foma_payload_bytes + 1;
        let foma_off = runtime_off + LEN_FIELD_SIZE;
        bad_foma[foma_off..foma_off + LEN_FIELD_SIZE].copy_from_slice(&over_foma.to_le_bytes());
        assert_eq!(
            read_pack_with_limits(&bad_foma, limits),
            Err(PgPackError::LengthExceedsLimit {
                what: "foma payload",
                declared: over_foma,
                limit: limits.version.max_foma_payload_bytes,
            }),
            "{label}: foma limit"
        );

        // Each section fits individually, but their combined total exceeds max_total_bytes.
        let mut bad_total = base.clone();
        let half_over = limits.version.max_total_bytes / 2 + 1024;
        assert!(half_over <= limits.version.max_runtime_payload_bytes);
        assert!(half_over <= limits.version.max_foma_payload_bytes);
        bad_total[runtime_off..runtime_off + LEN_FIELD_SIZE]
            .copy_from_slice(&half_over.to_le_bytes());
        bad_total[foma_off..foma_off + LEN_FIELD_SIZE].copy_from_slice(&half_over.to_le_bytes());
        assert!(
            matches!(
                read_pack_with_limits(&bad_total, limits),
                Err(PgPackError::TotalLengthExceedsLimit { .. })
            ),
            "{label}: total limit"
        );
    }
}

#[test]
fn read_pack_with_limits_enforces_require_valid_signature() {
    let unsigned_manifest =
        synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    let unsigned_bytes = write_pack_v1(
        &unsigned_manifest,
        SYNTHETIC_RUNTIME_PAYLOAD,
        SYNTHETIC_FOMA_PAYLOAD,
    )
    .unwrap();
    let strict = PackLimits::untrusted_native().with_require_valid_signature(true);
    assert_eq!(
        read_pack_with_limits(&unsigned_bytes, strict),
        Err(PgPackError::SignatureRequired)
    );

    // Valid digest and fingerprint, but signature public key belongs to a different seed.
    let mut bad_sig_manifest = unsigned_manifest.clone();
    let msg = signature::domain_separated_signed_bytes(
        CONTAINER_VERSION_V1,
        unsigned_manifest.to_canonical_json().as_bytes(),
        SYNTHETIC_RUNTIME_PAYLOAD,
        SYNTHETIC_FOMA_PAYLOAD,
    );
    let mut sig = signature::sign(&[3u8; 32], &msg, None);
    sig.public_key_hex = signature::sign(&[9u8; 32], &msg, None).public_key_hex;
    bad_sig_manifest.signature = Some(sig);
    let bad_sig_bytes = write_pack_v1(
        &bad_sig_manifest,
        SYNTHETIC_RUNTIME_PAYLOAD,
        SYNTHETIC_FOMA_PAYLOAD,
    )
    .unwrap();
    assert_eq!(
        read_pack_with_limits(&bad_sig_bytes, strict),
        Err(PgPackError::InvalidSignature)
    );

    // Validly signed pack succeeds under require_valid_signature(true).
    let mut valid_manifest = unsigned_manifest;
    valid_manifest.signature = Some(signature::sign(&[3u8; 32], &msg, None));
    let valid_bytes = write_pack_v1(
        &valid_manifest,
        SYNTHETIC_RUNTIME_PAYLOAD,
        SYNTHETIC_FOMA_PAYLOAD,
    )
    .unwrap();
    let read = read_pack_with_limits(&valid_bytes, strict).expect("valid signature passes");
    assert_eq!(read.signature_state, SignatureState::Valid);
}

#[test]
fn read_pack_rejects_unknown_fields_in_manifest_and_nested_structs() {
    let manifest = synthetic_rich_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    let base_value: serde_json::Value =
        serde_json::from_str(&manifest.to_canonical_json()).expect("valid JSON");

    let mut top = base_value.clone();
    top["unexpected_top"] = serde_json::json!(1);

    let mut req = base_value.clone();
    req["required_runtime_features"]["unexpected_req"] = serde_json::json!(1);

    let mut lic = base_value.clone();
    lic["license"]["unexpected_lic"] = serde_json::json!(1);

    let mut lic_class = base_value.clone();
    lic_class["license"]["class"]["unexpected_class"] = serde_json::json!(1);

    let mut sig = base_value.clone();
    sig["signature"]["unexpected_sig"] = serde_json::json!(1);

    let mut assessment = base_value.clone();
    assessment["backend_assessments"][0]["unexpected_assessment"] = serde_json::json!(1);

    let mut cost = base_value.clone();
    cost["backend_assessments"][0]["cost_evidence"][0]["unexpected_cost"] = serde_json::json!(1);

    let mut advice = base_value.clone();
    advice["backend_assessments"][0]["advice_references"][0]["unexpected_advice"] =
        serde_json::json!(1);

    for (label, mutated) in [
        ("PackManifest", top),
        ("RequiredRuntimeFeatures", req),
        ("LicenseDeclaration", lic),
        ("LicenseClass", lic_class),
        ("SignatureBlock", sig),
        ("BackendAssessment", assessment),
        ("BackendCostEvidence", cost),
        ("BackendAdviceReference", advice),
    ] {
        let json = serde_json::to_string_pretty(&mutated).unwrap();
        let mut pack = Vec::new();
        pack.extend_from_slice(&MAGIC);
        pack.extend_from_slice(&CONTAINER_VERSION_V1.to_le_bytes());
        pack.extend_from_slice(&(json.len() as u64).to_le_bytes());
        pack.extend_from_slice(&(SYNTHETIC_RUNTIME_PAYLOAD.len() as u64).to_le_bytes());
        pack.extend_from_slice(&(SYNTHETIC_FOMA_PAYLOAD.len() as u64).to_le_bytes());
        pack.extend_from_slice(json.as_bytes());
        pack.extend_from_slice(SYNTHETIC_RUNTIME_PAYLOAD);
        pack.extend_from_slice(SYNTHETIC_FOMA_PAYLOAD);
        let digest = Sha256::digest(&pack);
        pack.extend_from_slice(&digest);

        let err = read_pack_with_limits(&pack, PackLimits::untrusted_native())
            .expect_err(&format!("{label}: unknown field must be rejected"));
        assert!(
            matches!(err, PgPackError::ManifestJson(_)),
            "{label}: expected ManifestJson, got {err:?}"
        );
    }
}

#[cfg(feature = "foma-gzip-check")]
#[test]
fn gzip_bomb_exceeding_uncompressed_limit_is_rejected_without_oom() {
    // 65 MiB of zeros compresses to ~65 KiB and exceeds untrusted_wasm's 64 MiB uncompressed limit.
    let bomb = gzip_compress(&vec![0u8; 65 * 1024 * 1024]);
    let manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, &bomb);
    let pack = write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, &bomb).unwrap();

    // Disable ratio cap here so the uncompressed-size cap triggers cleanly.
    let mut limits = PackLimits::untrusted_wasm();
    limits.max_foma_compression_ratio = None;
    assert_eq!(
        read_pack_with_limits(&pack, limits),
        Err(PgPackError::FomaUncompressedExceedsLimit {
            limit: 64 * 1024 * 1024,
        })
    );
}

#[cfg(feature = "foma-gzip-check")]
#[test]
fn gzip_bomb_exceeding_compression_ratio_above_floor_is_rejected() {
    // 2 MiB of zeros stays far below 256 MiB uncompressed limit, but compresses ~1000:1 above the 1 MiB floor.
    let bomb = gzip_compress(&vec![0u8; 2 * 1024 * 1024]);
    let manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, &bomb);
    let pack = write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, &bomb).unwrap();

    let err = read_pack_with_limits(&pack, PackLimits::untrusted_native())
        .expect_err("high-ratio gzip bomb above 1 MiB floor must fail");
    match err {
        PgPackError::FomaCompressionRatioExceedsLimit {
            compressed,
            uncompressed,
            max_ratio,
        } => {
            assert_eq!(compressed, bomb.len() as u64);
            assert_eq!(max_ratio, 100);
            assert!(uncompressed >= PackLimits::untrusted_native().foma_ratio_floor_bytes);
            assert!(uncompressed > compressed * u64::from(max_ratio));
        }
        other => panic!("expected FomaCompressionRatioExceedsLimit, got {other:?}"),
    }
}

#[cfg(feature = "foma-gzip-check")]
#[test]
fn multi_member_concatenated_gzip_bomb_is_caught() {
    // Each member alone is 600 KiB (below the 1 MiB floor), but concatenated they sum to 1.2 MiB.
    let member = gzip_compress(&vec![0u8; 600 * 1024]);
    let mut bomb = Vec::with_capacity(member.len() * 2);
    bomb.extend_from_slice(&member);
    bomb.extend_from_slice(&member);

    let manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, &bomb);
    let pack = write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, &bomb).unwrap();

    assert!(matches!(
        read_pack_with_limits(&pack, PackLimits::untrusted_native()),
        Err(PgPackError::FomaCompressionRatioExceedsLimit { .. })
    ));

    // Also verify multi-member bomb triggers the uncompressed limit when capped below 1 MiB.
    let mut size_capped = PackLimits::untrusted_native();
    size_capped.max_foma_uncompressed_bytes = Some(1024 * 1024);
    size_capped.max_foma_compression_ratio = None;
    assert_eq!(
        read_pack_with_limits(&pack, size_capped),
        Err(PgPackError::FomaUncompressedExceedsLimit { limit: 1024 * 1024 })
    );
}

#[cfg(feature = "foma-gzip-check")]
#[test]
fn tiny_gzipped_foma_below_floor_with_high_ratio_still_passes() {
    // 256 KiB of zeros compresses > 800:1, but stays under the 1 MiB ratio floor.
    let tiny = gzip_compress(&vec![0u8; 256 * 1024]);
    assert!(256 * 1024 > tiny.len() * 100);
    let manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, &tiny);
    let pack = write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, &tiny).unwrap();

    let read_native =
        read_pack_with_limits(&pack, PackLimits::untrusted_native()).expect("below 1 MiB floor");
    assert_eq!(read_native.foma_payload, tiny);
    let read_wasm =
        read_pack_with_limits(&pack, PackLimits::untrusted_wasm()).expect("below 1 MiB floor");
    assert_eq!(read_wasm.foma_payload, tiny);
}

#[cfg(feature = "foma-gzip-check")]
#[test]
fn realistic_low_ratio_gzipped_foma_above_floor_passes() {
    // Deterministic incompressible synthetic bytes keep gzip ratio near 1:1 above 1 MiB.
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut data = vec![0u8; 1_200_000];
    for byte in &mut data {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        *byte = (state >> 56) as u8;
    }
    let gz = gzip_compress(&data);
    let manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, &gz);
    let pack = write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, &gz).unwrap();

    let read = read_pack_with_limits(&pack, PackLimits::untrusted_native())
        .expect("low-ratio gzipped foma above floor must pass");
    assert_eq!(read.foma_payload, gz);
}

#[cfg(feature = "foma-gzip-check")]
#[test]
fn corrupt_or_truncated_gzip_foma_returns_foma_gzip_corrupt() {
    let valid_gz = gzip_compress(b"synthetic-foma-fst-payload-content");

    // Truncated gzip header / stream.
    let truncated = &valid_gz[..valid_gz.len() / 2];
    let manifest_trunc = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, truncated);
    let pack_trunc = write_pack_v1(&manifest_trunc, SYNTHETIC_RUNTIME_PAYLOAD, truncated).unwrap();
    assert!(matches!(
        read_pack_with_limits(&pack_trunc, PackLimits::untrusted_native()),
        Err(PgPackError::FomaGzipCorrupt(_))
    ));

    // Valid first gzip member followed by trailing corrupt bytes.
    let mut trailing_corrupt = valid_gz.clone();
    trailing_corrupt.extend_from_slice(&[0xff, 0x00, 0xab]);
    let manifest_trail = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, &trailing_corrupt);
    let pack_trail = write_pack_v1(
        &manifest_trail,
        SYNTHETIC_RUNTIME_PAYLOAD,
        &trailing_corrupt,
    )
    .unwrap();
    assert!(matches!(
        read_pack_with_limits(&pack_trail, PackLimits::untrusted_native()),
        Err(PgPackError::FomaGzipCorrupt(_))
    ));
}

#[cfg(not(feature = "foma-gzip-check"))]
#[test]
fn gzip_check_unavailable_fails_loudly_when_limits_requested() {
    let fake_gz = [0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00];
    let manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, &fake_gz);
    let pack = write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, &fake_gz).unwrap();
    let mut limits = PackLimits::untrusted_native();
    limits.max_foma_uncompressed_bytes = Some(1024);
    assert_eq!(
        read_pack_with_limits(&pack, limits),
        Err(PgPackError::GzipCheckUnavailable)
    );
}

#[test]
fn text_policy_round_trips_and_enforces_max_text_policy_bytes() {
    let mut manifest = synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    manifest.text_policy = Some("format = \"pangloss-text-policy/v1\"\n".to_string());
    let manifest_no_sig_json = manifest.to_canonical_json();
    let message = signature::domain_separated_signed_bytes(
        CONTAINER_VERSION_V1,
        manifest_no_sig_json.as_bytes(),
        SYNTHETIC_RUNTIME_PAYLOAD,
        SYNTHETIC_FOMA_PAYLOAD,
    );
    manifest.signature = Some(signature::sign(&[7u8; 32], &message, None));
    let bytes =
        write_pack_v1(&manifest, SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD).unwrap();

    let read = read_pack(&bytes).expect("pack with valid text_policy reads");
    assert_eq!(read.manifest.text_policy, manifest.text_policy);
    assert_eq!(read.signature_state, SignatureState::Valid);

    let mut tight = PackLimits::trusted_v1();
    tight.max_text_policy_bytes = 16;
    assert_eq!(
        read_pack_with_limits(&bytes, tight),
        Err(PgPackError::TextPolicyExceedsLimit {
            declared: manifest.text_policy.as_ref().unwrap().len(),
            limit: 16,
        })
    );

    let mut oversized_manifest =
        synthetic_manifest_for(SYNTHETIC_RUNTIME_PAYLOAD, SYNTHETIC_FOMA_PAYLOAD);
    oversized_manifest.text_policy = Some("x".repeat(DEFAULT_MAX_TEXT_POLICY_BYTES + 1));
    let oversized_pack = write_pack_v1(
        &oversized_manifest,
        SYNTHETIC_RUNTIME_PAYLOAD,
        SYNTHETIC_FOMA_PAYLOAD,
    )
    .unwrap();
    for limits in [
        PackLimits::trusted_v1(),
        PackLimits::untrusted_native(),
        PackLimits::untrusted_wasm(),
    ] {
        assert_eq!(
            read_pack_with_limits(&oversized_pack, limits),
            Err(PgPackError::TextPolicyExceedsLimit {
                declared: DEFAULT_MAX_TEXT_POLICY_BYTES + 1,
                limit: DEFAULT_MAX_TEXT_POLICY_BYTES,
            })
        );
    }
}
