use sha2::{Digest, Sha256};

use super::*;
use crate::compat::RequiredRuntimeFeatures;
use crate::tier0::{Tier0AcceptedList, Tier0Error, MAX_TIER0_WORDS};
use pg_health::health::HealthReport;

fn v2_manifest(
    runtime: &[u8],
    foma: &[u8],
    meta: Option<&[u8]>,
    screen: Option<&[u8]>,
    tier0: Option<&[u8]>,
) -> PackManifest {
    PackManifest {
        manifest_schema_version: crate::manifest::MANIFEST_SCHEMA_VERSION,
        grammar_id: "pg1:0000:none:0.47.0".to_string(),
        package_fingerprint: fingerprint_v2_hex(runtime, foma, meta, screen, tier0),
        required_runtime_features: RequiredRuntimeFeatures {
            payload_format_version: CONTAINER_VERSION,
            runtime_operations: vec![],
            foma_feature_level: 1,
            hc_port_semver: (0, 47, 0),
            extensions: vec![],
        },
        fst_health: HealthReport::new(vec![]),
        backend_assessments: vec![],
        license: None,
        created_by: "v2-test".to_string(),
        created_at: "2026-12-19T00:00:00Z".to_string(),
        text_policy: Some("schema = \"pangloss-text-policy\"\n".to_string()),
        signature: None,
    }
}

type RawV2Entry<'a> = ([u8; 4], u32, Option<u64>, &'a [u8]);

fn raw_v2(entries: &[RawV2Entry<'_>]) -> Vec<u8> {
    let header_end = (V2_HEADER_PREFIX_LEN + entries.len() * SECTION_DIR_ENTRY_LEN) as u64;
    let mut out = Vec::new();
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    let mut offset = header_end;
    for (tag, flags, explicit_offset, data) in entries {
        out.extend_from_slice(tag);
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&explicit_offset.unwrap_or(offset).to_le_bytes());
        out.extend_from_slice(&(data.len() as u64).to_le_bytes());
        offset += data.len() as u64;
    }
    for (_, _, _, data) in entries {
        out.extend_from_slice(data);
    }
    let digest = Sha256::digest(&out);
    out.extend_from_slice(&digest);
    out
}

#[test]
fn v2_round_trip_all_sections_and_trng_outside_signature_and_fingerprint() {
    let runtime = b"runtime-v2";
    let foma = b"";
    let meta = b"{\"meta\":1}";
    let screen = b"PGCL\x01\x00\x00\x00";
    let tier0 = Tier0AcceptedList::from_words(["beta", "alpha", "alpha"], MAX_TIER0_WORDS)
        .unwrap()
        .encode();
    let trng_a = b"{\"counts\":1}";
    let trng_b = b"{\"counts\":2}";

    let mut manifest = v2_manifest(runtime, foma, Some(meta), Some(screen), Some(&tier0));
    let unsigned = manifest.to_canonical_json();
    let msg = signature::domain_separated_signed_bytes_v2(
        2,
        unsigned.as_bytes(),
        runtime,
        0,
        foma,
        Some(meta),
        0,
        Some(screen),
        0,
        Some(&tier0),
    );
    manifest.signature = Some(signature::sign(&[9u8; 32], &msg, Some("k1".into())));

    let bytes_a = write_pack_v2(
        &manifest,
        &PackV2Sections {
            runtime_payload: runtime,
            runtime_flags: 0,
            foma_payload: foma,
            meta_payload: Some(meta),
            meta_flags: 0,
            screen_payload: Some(screen),
            screen_flags: 0,
            tier0_payload: Some(&tier0),
            training_payload: Some(trng_a),
            morphlm_payload: None,
            morphlm_vocab_payload: None,
            speller_weights_payload: None,
        },
    )
    .unwrap();
    let bytes_b = write_pack_v2(
        &manifest,
        &PackV2Sections {
            runtime_payload: runtime,
            runtime_flags: 0,
            foma_payload: foma,
            meta_payload: Some(meta),
            meta_flags: 0,
            screen_payload: Some(screen),
            screen_flags: 0,
            tier0_payload: Some(&tier0),
            training_payload: Some(trng_b),
            morphlm_payload: None,
            morphlm_vocab_payload: None,
            speller_weights_payload: None,
        },
    )
    .unwrap();

    let read_a = read_pack_with_limits(&bytes_a, PackLimits::untrusted_native()).unwrap();
    let read_b = read_pack_with_limits(&bytes_b, PackLimits::untrusted_native()).unwrap();
    assert_eq!(read_a.container_version, 2);
    assert_eq!(read_a.signature_state, SignatureState::Valid);
    assert_eq!(read_b.signature_state, SignatureState::Valid);
    assert_eq!(read_a.meta_payload.as_deref(), Some(&meta[..]));
    assert_eq!(read_a.screen_payload.as_deref(), Some(&screen[..]));
    assert_eq!(read_a.tier0_payload.as_deref(), Some(&tier0[..]));
    assert_eq!(read_a.training_payload.as_deref(), Some(&trng_a[..]));
    assert_eq!(read_b.training_payload.as_deref(), Some(&trng_b[..]));
}

#[test]
fn v2_directory_hardening_rejects_before_allocation() {
    let manifest_bytes = v2_manifest(b"r", b"", None, None, None)
        .to_canonical_json()
        .into_bytes();

    // section_count == 0
    let mut zero = Vec::new();
    zero.extend_from_slice(&MAGIC);
    zero.extend_from_slice(&2u32.to_le_bytes());
    zero.extend_from_slice(&0u32.to_le_bytes());
    zero.extend_from_slice(&[0u8; 32]);
    assert_eq!(
        read_pack(&zero),
        Err(PgPackError::InvalidSectionCount {
            count: 0,
            max: MAX_SECTIONS_V2
        })
    );

    // section_count > 16
    let mut too_many = Vec::new();
    too_many.extend_from_slice(&MAGIC);
    too_many.extend_from_slice(&2u32.to_le_bytes());
    too_many.extend_from_slice(&17u32.to_le_bytes());
    too_many.extend_from_slice(&[0u8; 32]);
    assert_eq!(
        read_pack(&too_many),
        Err(PgPackError::InvalidSectionCount {
            count: 17,
            max: MAX_SECTIONS_V2
        })
    );

    // Unknown tag
    let bad_tag = raw_v2(&[
        (TAG_MNFT, 0, None, &manifest_bytes),
        (*b"XXXX", 0, None, b"r"),
    ]);
    assert_eq!(
        read_pack(&bad_tag),
        Err(PgPackError::UnknownSectionTag { tag: *b"XXXX" })
    );

    // Duplicate tag
    let dup_tag = raw_v2(&[
        (TAG_MNFT, 0, None, &manifest_bytes),
        (TAG_RUNT, 0, None, b"r"),
        (TAG_RUNT, 0, None, b"r"),
    ]);
    assert_eq!(
        read_pack(&dup_tag),
        Err(PgPackError::DuplicateSectionTag { tag: TAG_RUNT })
    );

    // Unknown directory flags bit
    let bad_flags = raw_v2(&[
        (TAG_MNFT, 0, None, &manifest_bytes),
        (TAG_RUNT, 1 << 7, None, b"r"),
    ]);
    assert_eq!(
        read_pack(&bad_flags),
        Err(PgPackError::UnknownSectionFlags { flags: 1 << 7 })
    );

    // Non-contiguous offset (gap)
    let gap_offset =
        (V2_HEADER_PREFIX_LEN + 2 * SECTION_DIR_ENTRY_LEN + manifest_bytes.len() + 4) as u64;
    let gap = raw_v2(&[
        (TAG_MNFT, 0, None, &manifest_bytes),
        (TAG_RUNT, 0, Some(gap_offset), b"r"),
    ]);
    assert!(matches!(
        read_pack(&gap),
        Err(PgPackError::NonContiguousSection { tag: TAG_RUNT, .. })
    ));

    // MNFT not first
    let wrong_order = raw_v2(&[
        (TAG_RUNT, 0, None, b"r"),
        (TAG_MNFT, 0, None, &manifest_bytes),
    ]);
    assert_eq!(read_pack(&wrong_order), Err(PgPackError::ManifestNotFirst));

    // Missing RUNT
    let no_runt = raw_v2(&[(TAG_MNFT, 0, None, &manifest_bytes)]);
    assert_eq!(
        read_pack(&no_runt),
        Err(PgPackError::MissingRequiredSection { tag: TAG_RUNT })
    );
}

#[test]
fn v2_pack_limits_match_buckets_lead_sign_off() {
    let native = PackLimits::untrusted_native().version;
    assert_eq!(native.max_meta_bytes, 64 * 1024 * 1024);
    assert_eq!(native.max_tier0_bytes, 2 * 1024 * 1024);
    assert_eq!(native.max_training_bytes, 16 * 1024 * 1024);
    assert_eq!(native.max_morphlm_bytes, 16 * 1024 * 1024);
    assert_eq!(native.max_morphlm_vocab_bytes, 8 * 1024 * 1024);
    assert_eq!(
        native.max_speller_weights_bytes,
        DEFAULT_MAX_SPELLER_WEIGHTS_BYTES
    );
    assert_eq!(native.max_screen_bytes, 128 * 1024 * 1024);
    assert_eq!(native.max_total_bytes, 200 * 1024 * 1024);

    let wasm = PackLimits::untrusted_wasm().version;
    assert_eq!(wasm.max_runtime_payload_bytes, 80 * 1024 * 1024);
    assert_eq!(wasm.max_meta_bytes, 36 * 1024 * 1024);
    assert_eq!(wasm.max_tier0_bytes, 2 * 1024 * 1024);
    assert_eq!(wasm.max_training_bytes, 8 * 1024 * 1024);
    assert_eq!(wasm.max_morphlm_bytes, 8 * 1024 * 1024);
    assert_eq!(wasm.max_morphlm_vocab_bytes, 4 * 1024 * 1024);
    assert_eq!(
        wasm.max_speller_weights_bytes,
        DEFAULT_MAX_SPELLER_WEIGHTS_BYTES
    );
    assert_eq!(wasm.max_screen_bytes, 48 * 1024 * 1024);
    assert_eq!(wasm.max_total_bytes, 64 * 1024 * 1024);
    assert_eq!(
        PackLimits::untrusted_wasm().max_text_policy_bytes,
        256 * 1024
    );
}

#[test]
fn tier0_round_trips_and_validates() {
    let list = Tier0AcceptedList::from_words(["z", "a", "m", "a"], MAX_TIER0_WORDS).unwrap();
    assert_eq!(list.words(), &["a", "m", "z"]);
    assert!(list.contains("m"));
    assert!(!list.contains("b"));

    let encoded = list.encode();
    let decoded = Tier0AcceptedList::decode(&encoded, 1024).unwrap();
    assert_eq!(decoded, list);

    assert_eq!(
        Tier0AcceptedList::decode(b"b\na\n", 1024),
        Err(Tier0Error::NotSortedUnique)
    );
    assert_eq!(
        Tier0AcceptedList::decode(b"a\na\n", 1024),
        Err(Tier0Error::NotSortedUnique)
    );
    assert_eq!(
        Tier0AcceptedList::decode(b"a\r\nb\n", 1024),
        Err(Tier0Error::InvalidEntry)
    );
    assert_eq!(
        Tier0AcceptedList::decode(&encoded, 2),
        Err(Tier0Error::ExceedsLimit {
            declared: encoded.len(),
            limit: 2,
        })
    );
}

#[test]
fn v2_rejects_gzip_flag_on_non_compressible_sections() {
    let manifest_bytes = v2_manifest(b"r", b"", None, None, None)
        .to_canonical_json()
        .into_bytes();

    for (tag, payload) in [
        (TAG_MNFT, manifest_bytes.as_slice()),
        (TAG_FOMA, b"f".as_slice()),
        (TAG_T0AC, b"a\n".as_slice()),
        (TAG_TRNG, b"{}".as_slice()),
        (TAG_MLM1, b"MLM1".as_slice()),
        (TAG_MLV1, b"{}".as_slice()),
        (TAG_SWGT, b"{}".as_slice()),
    ] {
        let mut entries = vec![(
            TAG_MNFT,
            if tag == TAG_MNFT {
                SECTION_FLAG_GZIP
            } else {
                0
            },
            None,
            manifest_bytes.as_slice(),
        )];
        entries.push((TAG_RUNT, 0, None, b"r"));
        if tag != TAG_MNFT {
            entries.push((tag, SECTION_FLAG_GZIP, None, payload));
        }
        let raw = raw_v2(&entries);
        assert_eq!(
            read_pack(&raw),
            Err(PgPackError::SectionFlagsNotAllowed {
                tag,
                flags: SECTION_FLAG_GZIP,
            }),
            "tag {tag:?} must reject SECTION_FLAG_GZIP"
        );
    }
}

#[test]
fn v2_rejects_overlap_truncated_trailing_and_oversized_text_policy() {
    let manifest = v2_manifest(b"runtime", b"", None, None, None);
    let manifest_bytes = manifest.to_canonical_json().into_bytes();

    // Overlapping offset (offset < end of previous section)
    let header_end = (V2_HEADER_PREFIX_LEN + 2 * SECTION_DIR_ENTRY_LEN) as u64;
    let overlap_offset = header_end + manifest_bytes.len() as u64 - 1;
    let overlap = raw_v2(&[
        (TAG_MNFT, 0, None, &manifest_bytes),
        (TAG_RUNT, 0, Some(overlap_offset), b"runtime"),
    ]);
    assert!(matches!(
        read_pack(&overlap),
        Err(PgPackError::NonContiguousSection { tag: TAG_RUNT, .. })
    ));

    // Truncated & trailing bytes
    let valid = write_pack_v2(&manifest, &PackV2Sections::minimal(b"runtime", b"")).unwrap();
    assert!(matches!(
        read_pack(&valid[..valid.len() - 5]),
        Err(PgPackError::Truncated { .. })
    ));
    let mut trailing = valid.clone();
    trailing.push(0x42);
    assert_eq!(
        read_pack(&trailing),
        Err(PgPackError::TrailingBytes { extra: 1 })
    );

    // Oversized text_policy (> 256 KiB) rejected on both write and read
    let mut oversized_manifest = v2_manifest(b"runtime", b"", None, None, None);
    oversized_manifest.text_policy = Some("x".repeat(super::DEFAULT_MAX_TEXT_POLICY_BYTES + 1));
    assert_eq!(
        write_pack_v2(
            &oversized_manifest,
            &PackV2Sections::minimal(b"runtime", b"")
        ),
        Err(PgPackError::TextPolicyExceedsLimit {
            declared: super::DEFAULT_MAX_TEXT_POLICY_BYTES + 1,
            limit: super::DEFAULT_MAX_TEXT_POLICY_BYTES,
        })
    );
    let oversized_raw = raw_v2(&[
        (
            TAG_MNFT,
            0,
            None,
            oversized_manifest.to_canonical_json().as_bytes(),
        ),
        (TAG_RUNT, 0, None, b"runtime"),
    ]);
    assert_eq!(
        read_pack_with_limits(&oversized_raw, PackLimits::untrusted_native()),
        Err(PgPackError::TextPolicyExceedsLimit {
            declared: super::DEFAULT_MAX_TEXT_POLICY_BYTES + 1,
            limit: super::DEFAULT_MAX_TEXT_POLICY_BYTES,
        })
    );
}

#[cfg(feature = "foma-gzip-check")]
#[test]
fn v2_compressed_runt_and_scrn_clamp_to_section_limit_and_ratio_cap() {
    use std::io::Write;
    let gzip = |data: &[u8]| {
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        enc.write_all(data).unwrap();
        enc.finish().unwrap()
    };

    // High-ratio bomb above 1 MiB floor fails ratio cap on both RUNT and SCRN.
    let bomb = gzip(&vec![0u8; 2 * 1024 * 1024]);
    let manifest_runt = v2_manifest(&bomb, b"", None, None, None);
    let pack_runt = write_pack_v2(
        &manifest_runt,
        &PackV2Sections {
            runtime_payload: &bomb,
            runtime_flags: SECTION_FLAG_GZIP,
            foma_payload: b"",
            meta_payload: None,
            meta_flags: 0,
            screen_payload: None,
            screen_flags: 0,
            tier0_payload: None,
            training_payload: None,
            morphlm_payload: None,
            morphlm_vocab_payload: None,
            speller_weights_payload: None,
        },
    )
    .unwrap();
    assert!(matches!(
        read_pack_with_limits(&pack_runt, PackLimits::untrusted_native()),
        Err(PgPackError::CompressionRatioExceedsLimit { .. })
    ));

    // Uncompressed cap clamps to section_max (49 MiB > 48 MiB WASM screen cap, < 80 MiB unpacked cap).
    let over_48_mib = gzip(&vec![0u8; 49 * 1024 * 1024]);
    let mut wasm_no_ratio = PackLimits::untrusted_wasm();
    wasm_no_ratio.max_foma_compression_ratio = None;
    let manifest_scrn = v2_manifest(b"r", b"", None, Some(&over_48_mib), None);
    let pack_scrn = write_pack_v2(
        &manifest_scrn,
        &PackV2Sections {
            runtime_payload: b"r",
            runtime_flags: 0,
            foma_payload: b"",
            meta_payload: None,
            meta_flags: 0,
            screen_payload: Some(&over_48_mib),
            screen_flags: SECTION_FLAG_GZIP,
            tier0_payload: None,
            training_payload: None,
            morphlm_payload: None,
            morphlm_vocab_payload: None,
            speller_weights_payload: None,
        },
    )
    .unwrap();
    assert_eq!(
        read_pack_with_limits(&pack_scrn, wasm_no_ratio),
        Err(PgPackError::UncompressedExceedsLimit {
            section: "screen payload",
            limit: 48 * 1024 * 1024,
        })
    );
}

#[test]
fn v2_tampering_meta_or_section_flags_is_detected() {
    let runtime = b"runtime-payload";
    let meta = b"{\"meta\":1}";
    let screen = b"PGCL\x01\x00\x00\x00";
    let mut manifest = v2_manifest(runtime, b"", Some(meta), Some(screen), None);
    let unsigned = manifest.to_canonical_json();
    let msg = signature::domain_separated_signed_bytes_v2(
        2,
        unsigned.as_bytes(),
        runtime,
        0,
        b"",
        Some(meta),
        0,
        Some(screen),
        0,
        None,
    );
    manifest.signature = Some(signature::sign(&[11u8; 32], &msg, None));
    let manifest_bytes = manifest.to_canonical_json().into_bytes();

    let flipped_flag = raw_v2(&[
        (TAG_MNFT, 0, None, &manifest_bytes),
        (TAG_RUNT, SECTION_FLAG_GZIP, None, runtime),
        (TAG_META, 0, None, meta),
        (TAG_SCRN, 0, None, screen),
    ]);
    assert_eq!(
        read_pack_with_limits(
            &flipped_flag,
            PackLimits::untrusted_native().with_require_valid_signature(true)
        ),
        Err(PgPackError::InvalidSignature)
    );

    let unsigned_manifest = v2_manifest(runtime, b"", Some(meta), Some(screen), None);
    let swapped_meta = raw_v2(&[
        (
            TAG_MNFT,
            0,
            None,
            unsigned_manifest.to_canonical_json().as_bytes(),
        ),
        (TAG_RUNT, 0, None, runtime),
        (TAG_META, 0, None, b"{\"meta\":2}"),
        (TAG_SCRN, 0, None, screen),
    ]);
    assert_eq!(
        read_pack(&swapped_meta),
        Err(PgPackError::FingerprintMismatch)
    );
}

#[test]
fn replace_training_section_v2_preserves_signature_and_fingerprint() {
    let runtime = b"runtime-payload";
    let meta = b"{\"meta\":1}";
    let mut manifest = v2_manifest(runtime, b"", Some(meta), None, None);
    let unsigned = manifest.to_canonical_json();
    let msg = signature::domain_separated_signed_bytes_v2(
        2,
        unsigned.as_bytes(),
        runtime,
        0,
        b"",
        Some(meta),
        0,
        None,
        0,
        None,
    );
    manifest.signature = Some(signature::sign(&[13u8; 32], &msg, Some("pub1".into())));

    let original = write_pack_v2(
        &manifest,
        &PackV2Sections {
            runtime_payload: runtime,
            runtime_flags: 0,
            foma_payload: b"",
            meta_payload: Some(meta),
            meta_flags: 0,
            screen_payload: None,
            screen_flags: 0,
            tier0_payload: None,
            training_payload: None,
            morphlm_payload: None,
            morphlm_vocab_payload: None,
            speller_weights_payload: None,
        },
    )
    .unwrap();
    let limits = PackLimits::untrusted_native().with_require_valid_signature(true);

    // Attach TRNG.
    let trng_v1 = br#"{"schema":"pangloss.pack-morpheme-stats","v":1}"#;
    let with_trng = replace_training_section_v2(&original, Some(trng_v1), limits).unwrap();
    let read_v1 = read_pack_with_limits(&with_trng, limits).unwrap();
    assert_eq!(read_v1.signature_state, SignatureState::Valid);
    assert_eq!(
        read_v1.manifest.package_fingerprint,
        manifest.package_fingerprint
    );
    assert_eq!(read_v1.training_payload.as_deref(), Some(&trng_v1[..]));

    // Replace TRNG.
    let trng_v2 = br#"{"schema":"pangloss.pack-morpheme-stats","v":2}"#;
    let replaced = replace_training_section_v2(&with_trng, Some(trng_v2), limits).unwrap();
    let read_v2 = read_pack_with_limits(&replaced, limits).unwrap();
    assert_eq!(read_v2.signature_state, SignatureState::Valid);
    assert_eq!(
        read_v2.manifest.package_fingerprint,
        manifest.package_fingerprint
    );
    assert_eq!(read_v2.training_payload.as_deref(), Some(&trng_v2[..]));

    // Remove TRNG.
    let removed = replace_training_section_v2(&replaced, None, limits).unwrap();
    let read_none = read_pack_with_limits(&removed, limits).unwrap();
    assert_eq!(read_none.signature_state, SignatureState::Valid);
    assert_eq!(read_none.training_payload, None);
    assert_eq!(removed, original);

    // Reject oversized TRNG on replace.
    let too_big = vec![b'x'; limits.version.max_training_bytes as usize + 1];
    assert_eq!(
        replace_training_section_v2(&original, Some(&too_big), limits),
        Err(PgPackError::LengthExceedsLimit {
            what: "training payload",
            declared: limits.version.max_training_bytes + 1,
            limit: limits.version.max_training_bytes,
        })
    );

    // Reject v1 container.
    let v1_manifest = PackManifest {
        package_fingerprint: fingerprint_hex(b"r", b""),
        ..manifest.clone()
    };
    let v1_bytes = write_pack_v1(&v1_manifest, b"r", b"").unwrap();
    assert_eq!(
        replace_training_section_v2(&v1_bytes, Some(trng_v1), PackLimits::untrusted_native()),
        Err(PgPackError::UnsupportedVersion { found: 1 })
    );
}

#[test]
fn v2_training_section_enforces_limits_and_disallows_gzip() {
    let manifest_bytes = v2_manifest(b"r", b"", None, None, None)
        .to_canonical_json()
        .into_bytes();

    // Declared TRNG exceeding 16 MiB native and 8 MiB WASM caps is rejected zero-alloc before SHA-256.
    let craft_trng_len = |declared: u64| {
        let count = 3u32;
        let header_end = (V2_HEADER_PREFIX_LEN + (count as usize) * SECTION_DIR_ENTRY_LEN) as u64;
        let mut buf = Vec::new();
        buf.extend_from_slice(&MAGIC);
        buf.extend_from_slice(&2u32.to_le_bytes());
        buf.extend_from_slice(&count.to_le_bytes());

        let mnft_off = header_end;
        let runt_off = mnft_off + manifest_bytes.len() as u64;
        let trng_off = runt_off + 1;
        for (tag, off, len) in [
            (TAG_MNFT, mnft_off, manifest_bytes.len() as u64),
            (TAG_RUNT, runt_off, 1u64),
            (TAG_TRNG, trng_off, declared),
        ] {
            buf.extend_from_slice(&tag);
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&off.to_le_bytes());
            buf.extend_from_slice(&len.to_le_bytes());
        }
        buf.extend_from_slice(&manifest_bytes);
        buf.extend_from_slice(b"r");
        buf.extend_from_slice(&[0u8; 32]); // fake digest proves rejection happens before digest/alloc
        buf
    };

    let native_limit = PackLimits::untrusted_native().version.max_training_bytes;
    assert_eq!(native_limit, 16 * 1024 * 1024);
    assert_eq!(
        read_pack_with_limits(
            &craft_trng_len(native_limit + 1),
            PackLimits::untrusted_native()
        ),
        Err(PgPackError::LengthExceedsLimit {
            what: "training payload",
            declared: native_limit + 1,
            limit: native_limit,
        })
    );

    let wasm_limit = PackLimits::untrusted_wasm().version.max_training_bytes;
    assert_eq!(wasm_limit, 8 * 1024 * 1024);
    assert_eq!(
        read_pack_with_limits(
            &craft_trng_len(wasm_limit + 1),
            PackLimits::untrusted_wasm()
        ),
        Err(PgPackError::LengthExceedsLimit {
            what: "training payload",
            declared: wasm_limit + 1,
            limit: wasm_limit,
        })
    );

    // Gzip flag on TRNG is rejected before allocation.
    let gzip_trng = raw_v2(&[
        (TAG_MNFT, 0, None, &manifest_bytes),
        (TAG_RUNT, 0, None, b"r"),
        (TAG_TRNG, SECTION_FLAG_GZIP, None, b"{}"),
    ]);
    assert_eq!(
        read_pack_with_limits(&gzip_trng, PackLimits::untrusted_native()),
        Err(PgPackError::SectionFlagsNotAllowed {
            tag: TAG_TRNG,
            flags: SECTION_FLAG_GZIP,
        })
    );
}

#[cfg(feature = "foma-gzip-check")]
#[test]
fn v2_gzip_refusals_name_the_section_that_failed() {
    use std::io::Write;
    let gzip = |data: &[u8]| {
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        enc.write_all(data).unwrap();
        enc.finish().unwrap()
    };
    let mut limits = PackLimits::untrusted_wasm();
    limits.version.max_runtime_payload_bytes = 64 * 1024;
    limits.version.max_meta_bytes = 64 * 1024;
    limits.version.max_screen_bytes = 64 * 1024;
    limits.max_foma_compression_ratio = None;

    let over = gzip(&vec![0u8; 65 * 1024]);
    let broken = b"\x1f\x8b\x08\x00not a gzip stream".to_vec();
    let refusal = |slot: &str, payload: &[u8], limits: PackLimits| {
        let meta = (slot == "meta").then_some(payload);
        let screen = (slot == "screen").then_some(payload);
        let runtime: &[u8] = if slot == "runtime" { payload } else { b"r" };
        let flags = |on: bool| if on { SECTION_FLAG_GZIP } else { 0 };
        let pack = write_pack_v2(
            &v2_manifest(runtime, b"", meta, screen, None),
            &PackV2Sections {
                runtime_payload: runtime,
                runtime_flags: flags(slot == "runtime"),
                foma_payload: b"",
                meta_payload: meta,
                meta_flags: flags(meta.is_some()),
                screen_payload: screen,
                screen_flags: flags(screen.is_some()),
                tier0_payload: None,
                training_payload: None,
                morphlm_payload: None,
                morphlm_vocab_payload: None,
                speller_weights_payload: None,
            },
        )
        .unwrap();
        read_pack_with_limits(&pack, limits)
            .expect_err("refused")
            .to_string()
    };

    for (slot, name) in [
        ("runtime", "runtime payload"),
        ("meta", "metadata payload"),
        ("screen", "screen payload"),
    ] {
        assert_eq!(
            refusal(slot, &over, limits),
            format!("uncompressed {name} exceeds limit of 65536 byte(s)")
        );
        let message = refusal(slot, &broken, limits);
        assert!(
            message.starts_with(&format!("{name} gzip stream is corrupt or truncated: ")),
            "{message}"
        );
    }

    let mut ratio = PackLimits::untrusted_wasm();
    ratio.foma_ratio_floor_bytes = 1024;
    let message = refusal("runtime", &gzip(&vec![0u8; 512 * 1024]), ratio);
    assert!(
        message.starts_with("runtime payload gzip compression ratio ("),
        "{message}"
    );
}

#[test]
fn v2_mlm1_round_trips_and_stays_outside_signature_and_fingerprint() {
    let runtime = b"runtime-payload";
    let meta = b"{\"meta\":1}";
    let mut manifest = v2_manifest(runtime, b"", Some(meta), None, None);
    let unsigned = manifest.to_canonical_json();
    let msg = signature::domain_separated_signed_bytes_v2(
        2,
        unsigned.as_bytes(),
        runtime,
        0,
        b"",
        Some(meta),
        0,
        None,
        0,
        None,
    );
    manifest.signature = Some(signature::sign(&[17u8; 32], &msg, Some("mlm1-k".into())));

    let original = write_pack_v2(
        &manifest,
        &PackV2Sections {
            runtime_payload: runtime,
            runtime_flags: 0,
            foma_payload: b"",
            meta_payload: Some(meta),
            meta_flags: 0,
            screen_payload: None,
            screen_flags: 0,
            tier0_payload: None,
            training_payload: None,
            morphlm_payload: None,
            morphlm_vocab_payload: None,
            speller_weights_payload: None,
        },
    )
    .unwrap();
    let limits = PackLimits::untrusted_native().with_require_valid_signature(true);

    // Packs without MLM1 read identically with morphlm_payload: None.
    let read_orig = read_pack_with_limits(&original, limits).unwrap();
    assert_eq!(read_orig.signature_state, SignatureState::Valid);
    assert_eq!(read_orig.morphlm_payload, None);

    // Direct write with MLM1 round-trips byte-for-byte with valid signature.
    let mlm_a = b"MLM1\x01\x00\x00\x00weights-a";
    let written_a = write_pack_v2(
        &manifest,
        &PackV2Sections {
            runtime_payload: runtime,
            runtime_flags: 0,
            foma_payload: b"",
            meta_payload: Some(meta),
            meta_flags: 0,
            screen_payload: None,
            screen_flags: 0,
            tier0_payload: None,
            training_payload: None,
            morphlm_payload: Some(mlm_a),
            morphlm_vocab_payload: None,
            speller_weights_payload: None,
        },
    )
    .unwrap();
    let read_written = read_pack_with_limits(&written_a, limits).unwrap();
    assert_eq!(read_written.signature_state, SignatureState::Valid);
    assert_eq!(
        read_written.manifest.package_fingerprint,
        manifest.package_fingerprint
    );
    assert_eq!(read_written.morphlm_payload.as_deref(), Some(&mlm_a[..]));

    // Attach, mutate/replace, and strip MLM1 via replace_morphlm_section_v2.
    let with_mlm = replace_morphlm_section_v2(&original, Some(mlm_a), limits).unwrap();
    assert_eq!(with_mlm, written_a);
    let read_a = read_pack_with_limits(&with_mlm, limits).unwrap();
    assert_eq!(read_a.signature_state, SignatureState::Valid);
    assert_eq!(read_a.morphlm_payload.as_deref(), Some(&mlm_a[..]));

    let mlm_b = b"MLM1\x01\x00\x00\x00weights-b-mutated";
    let replaced = replace_morphlm_section_v2(&with_mlm, Some(mlm_b), limits).unwrap();
    let read_b = read_pack_with_limits(&replaced, limits).unwrap();
    assert_eq!(read_b.signature_state, SignatureState::Valid);
    assert_eq!(
        read_b.manifest.package_fingerprint,
        manifest.package_fingerprint
    );
    assert_eq!(read_b.morphlm_payload.as_deref(), Some(&mlm_b[..]));

    // Coexistence: replacing or removing either unsigned section preserves the other.
    let trng = br#"{"counts":1}"#;
    let with_both = replace_training_section_v2(&replaced, Some(trng), limits).unwrap();
    let read_both = read_pack_with_limits(&with_both, limits).unwrap();
    assert_eq!(read_both.signature_state, SignatureState::Valid);
    assert_eq!(read_both.training_payload.as_deref(), Some(&trng[..]));
    assert_eq!(read_both.morphlm_payload.as_deref(), Some(&mlm_b[..]));

    let replaced_mlm_with_trng =
        replace_morphlm_section_v2(&with_both, Some(mlm_a), limits).unwrap();
    let read_mlm_a_with_trng = read_pack_with_limits(&replaced_mlm_with_trng, limits).unwrap();
    assert_eq!(read_mlm_a_with_trng.signature_state, SignatureState::Valid);
    assert_eq!(
        read_mlm_a_with_trng.training_payload.as_deref(),
        Some(&trng[..])
    );
    assert_eq!(
        read_mlm_a_with_trng.morphlm_payload.as_deref(),
        Some(&mlm_a[..])
    );

    let stripped_trng = replace_training_section_v2(&with_both, None, limits).unwrap();
    let read_mlm_only = read_pack_with_limits(&stripped_trng, limits).unwrap();
    assert_eq!(read_mlm_only.signature_state, SignatureState::Valid);
    assert_eq!(read_mlm_only.training_payload, None);
    assert_eq!(read_mlm_only.morphlm_payload.as_deref(), Some(&mlm_b[..]));

    let stripped_mlm = replace_morphlm_section_v2(&with_both, None, limits).unwrap();
    let read_trng_only = read_pack_with_limits(&stripped_mlm, limits).unwrap();
    assert_eq!(read_trng_only.signature_state, SignatureState::Valid);
    assert_eq!(read_trng_only.training_payload.as_deref(), Some(&trng[..]));
    assert_eq!(read_trng_only.morphlm_payload, None);

    let removed = replace_morphlm_section_v2(&replaced, None, limits).unwrap();
    assert_eq!(removed, original);
    assert_eq!(
        read_pack_with_limits(&removed, limits)
            .unwrap()
            .signature_state,
        SignatureState::Valid
    );
}

#[test]
fn v2_mlm1_enforces_limits_v1_rejection_and_disallows_gzip() {
    let manifest = v2_manifest(b"r", b"", None, None, None);
    let manifest_bytes = manifest.to_canonical_json().into_bytes();

    // Declared MLM1 exceeding 16 MiB native and 8 MiB WASM caps is rejected zero-alloc before SHA-256.
    let craft_mlm1_len = |declared: u64| {
        let count = 3u32;
        let header_end = (V2_HEADER_PREFIX_LEN + (count as usize) * SECTION_DIR_ENTRY_LEN) as u64;
        let mut buf = Vec::new();
        buf.extend_from_slice(&MAGIC);
        buf.extend_from_slice(&2u32.to_le_bytes());
        buf.extend_from_slice(&count.to_le_bytes());

        let mnft_off = header_end;
        let runt_off = mnft_off + manifest_bytes.len() as u64;
        let mlm1_off = runt_off + 1;
        for (tag, off, len) in [
            (TAG_MNFT, mnft_off, manifest_bytes.len() as u64),
            (TAG_RUNT, runt_off, 1u64),
            (TAG_MLM1, mlm1_off, declared),
        ] {
            buf.extend_from_slice(&tag);
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&off.to_le_bytes());
            buf.extend_from_slice(&len.to_le_bytes());
        }
        buf.extend_from_slice(&manifest_bytes);
        buf.extend_from_slice(b"r");
        buf.extend_from_slice(&[0u8; 32]);
        buf
    };

    let native_limit = PackLimits::untrusted_native().version.max_morphlm_bytes;
    assert_eq!(native_limit, 16 * 1024 * 1024);
    assert_eq!(
        read_pack_with_limits(
            &craft_mlm1_len(native_limit + 1),
            PackLimits::untrusted_native()
        ),
        Err(PgPackError::LengthExceedsLimit {
            what: "morphlm payload",
            declared: native_limit + 1,
            limit: native_limit,
        })
    );

    let wasm_limit = PackLimits::untrusted_wasm().version.max_morphlm_bytes;
    assert_eq!(wasm_limit, 8 * 1024 * 1024);
    assert_eq!(
        read_pack_with_limits(
            &craft_mlm1_len(wasm_limit + 1),
            PackLimits::untrusted_wasm()
        ),
        Err(PgPackError::LengthExceedsLimit {
            what: "morphlm payload",
            declared: wasm_limit + 1,
            limit: wasm_limit,
        })
    );

    // Reject oversized MLM1 and v1 container on replace_morphlm_section_v2.
    let original = write_pack_v2(&manifest, &PackV2Sections::minimal(b"r", b"")).unwrap();
    let too_big = vec![0u8; native_limit as usize + 1];
    assert_eq!(
        replace_morphlm_section_v2(&original, Some(&too_big), PackLimits::untrusted_native()),
        Err(PgPackError::LengthExceedsLimit {
            what: "morphlm payload",
            declared: native_limit + 1,
            limit: native_limit,
        })
    );

    let v1_manifest = PackManifest {
        package_fingerprint: fingerprint_hex(b"r", b""),
        ..manifest
    };
    let v1_bytes = write_pack_v1(&v1_manifest, b"r", b"").unwrap();
    assert_eq!(
        replace_morphlm_section_v2(&v1_bytes, Some(b"MLM1"), PackLimits::untrusted_native()),
        Err(PgPackError::UnsupportedVersion { found: 1 })
    );

    // Gzip flag on MLM1 is rejected before allocation.
    let gzip_mlm1 = raw_v2(&[
        (TAG_MNFT, 0, None, &manifest_bytes),
        (TAG_RUNT, 0, None, b"r"),
        (TAG_MLM1, SECTION_FLAG_GZIP, None, b"MLM1"),
    ]);
    assert_eq!(
        read_pack_with_limits(&gzip_mlm1, PackLimits::untrusted_native()),
        Err(PgPackError::SectionFlagsNotAllowed {
            tag: TAG_MLM1,
            flags: SECTION_FLAG_GZIP,
        })
    );
}

#[test]
fn v2_mlv1_unsigned_roundtrip_coexistence_and_limits() {
    let runtime = b"runt-mlv1";
    let meta = b"meta-mlv1";
    let fp = fingerprint_v2_hex(runtime, b"", Some(meta), None, None);
    let mut manifest = v2_manifest(runtime, b"", Some(meta), None, None);
    assert_eq!(manifest.package_fingerprint, fp);
    let unsigned = manifest.to_canonical_json();
    let msg = signature::domain_separated_signed_bytes_v2(
        2,
        unsigned.as_bytes(),
        runtime,
        0,
        b"",
        Some(meta),
        0,
        None,
        0,
        None,
    );
    manifest.signature = Some(signature::sign(&[23u8; 32], &msg, Some("mlv1-k".into())));

    let original = write_pack_v2(
        &manifest,
        &PackV2Sections {
            runtime_payload: runtime,
            runtime_flags: 0,
            foma_payload: b"",
            meta_payload: Some(meta),
            meta_flags: 0,
            screen_payload: None,
            screen_flags: 0,
            tier0_payload: None,
            training_payload: None,
            morphlm_payload: None,
            morphlm_vocab_payload: None,
            speller_weights_payload: None,
        },
    )
    .unwrap();
    let limits = PackLimits::untrusted_native().with_require_valid_signature(true);

    let mlm = b"MLM1\x01\x00\x00\x00weights";
    let trng = br#"{"counts":1}"#;
    let mlv_a = br#"{"version":1,"root_to_id":{},"pos_to_id":{},"morph_to_id":{},"slot_to_id":{}}"#;
    let mlv_b = br#"{"version":1,"root_to_id":{"a:b":6},"pos_to_id":{"n":6},"morph_to_id":{},"slot_to_id":{}}"#;

    let with_mlv = replace_morphlm_vocab_section_v2(&original, Some(mlv_a), limits).unwrap();
    let read_mlv = read_pack_with_limits(&with_mlv, limits).unwrap();
    assert_eq!(read_mlv.signature_state, SignatureState::Valid);
    assert_eq!(
        read_mlv.manifest.package_fingerprint,
        manifest.package_fingerprint
    );
    assert_eq!(read_mlv.morphlm_vocab_payload.as_deref(), Some(&mlv_a[..]));

    // Coexistence across TRNG, MLM1, and MLV1.
    let with_trng = replace_training_section_v2(&with_mlv, Some(trng), limits).unwrap();
    let with_all = replace_morphlm_section_v2(&with_trng, Some(mlm), limits).unwrap();
    let read_all = read_pack_with_limits(&with_all, limits).unwrap();
    assert_eq!(read_all.signature_state, SignatureState::Valid);
    assert_eq!(read_all.training_payload.as_deref(), Some(&trng[..]));
    assert_eq!(read_all.morphlm_payload.as_deref(), Some(&mlm[..]));
    assert_eq!(read_all.morphlm_vocab_payload.as_deref(), Some(&mlv_a[..]));

    let replaced_mlv = replace_morphlm_vocab_section_v2(&with_all, Some(mlv_b), limits).unwrap();
    let read_replaced = read_pack_with_limits(&replaced_mlv, limits).unwrap();
    assert_eq!(read_replaced.signature_state, SignatureState::Valid);
    assert_eq!(read_replaced.training_payload.as_deref(), Some(&trng[..]));
    assert_eq!(read_replaced.morphlm_payload.as_deref(), Some(&mlm[..]));
    assert_eq!(
        read_replaced.morphlm_vocab_payload.as_deref(),
        Some(&mlv_b[..])
    );

    let stripped_mlv = replace_morphlm_vocab_section_v2(&replaced_mlv, None, limits).unwrap();
    let read_stripped = read_pack_with_limits(&stripped_mlv, limits).unwrap();
    assert_eq!(read_stripped.signature_state, SignatureState::Valid);
    assert_eq!(read_stripped.training_payload.as_deref(), Some(&trng[..]));
    assert_eq!(read_stripped.morphlm_payload.as_deref(), Some(&mlm[..]));
    assert_eq!(read_stripped.morphlm_vocab_payload, None);

    // Declared MLV1 exceeding 8 MiB native / 4 MiB WASM caps is rejected zero-alloc before SHA-256.
    let manifest_bytes = manifest.to_canonical_json().into_bytes();
    let craft_mlv1_len = |declared: u64| {
        let count = 3u32;
        let header_end = (V2_HEADER_PREFIX_LEN + (count as usize) * SECTION_DIR_ENTRY_LEN) as u64;
        let mut buf = Vec::new();
        buf.extend_from_slice(&MAGIC);
        buf.extend_from_slice(&2u32.to_le_bytes());
        buf.extend_from_slice(&count.to_le_bytes());
        let mnft_off = header_end;
        let runt_off = mnft_off + manifest_bytes.len() as u64;
        let mlv1_off = runt_off + 1;
        for (tag, off, len) in [
            (TAG_MNFT, mnft_off, manifest_bytes.len() as u64),
            (TAG_RUNT, runt_off, 1u64),
            (TAG_MLV1, mlv1_off, declared),
        ] {
            buf.extend_from_slice(&tag);
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&off.to_le_bytes());
            buf.extend_from_slice(&len.to_le_bytes());
        }
        buf.extend_from_slice(&manifest_bytes);
        buf.extend_from_slice(b"r");
        buf.extend_from_slice(&[0u8; 32]);
        buf
    };
    let native_limit = PackLimits::untrusted_native()
        .version
        .max_morphlm_vocab_bytes;
    assert_eq!(native_limit, 8 * 1024 * 1024);
    assert_eq!(
        read_pack_with_limits(
            &craft_mlv1_len(native_limit + 1),
            PackLimits::untrusted_native()
        ),
        Err(PgPackError::LengthExceedsLimit {
            what: "morphlm vocab payload",
            declared: native_limit + 1,
            limit: native_limit,
        })
    );
    let wasm_limit = PackLimits::untrusted_wasm().version.max_morphlm_vocab_bytes;
    assert_eq!(wasm_limit, 4 * 1024 * 1024);
    assert_eq!(
        read_pack_with_limits(
            &craft_mlv1_len(wasm_limit + 1),
            PackLimits::untrusted_wasm()
        ),
        Err(PgPackError::LengthExceedsLimit {
            what: "morphlm vocab payload",
            declared: wasm_limit + 1,
            limit: wasm_limit,
        })
    );
    let too_big = vec![0u8; native_limit as usize + 1];
    assert_eq!(
        replace_morphlm_vocab_section_v2(&original, Some(&too_big), PackLimits::untrusted_native()),
        Err(PgPackError::LengthExceedsLimit {
            what: "morphlm vocab payload",
            declared: native_limit + 1,
            limit: native_limit,
        })
    );
}

#[test]
fn v2_speller_weights_roundtrip_replace_tamper_limits_dup_and_unpacked_budget() {
    let runtime = br#"{"runtime":1}"#;
    let meta = br#"{"meta":1}"#;
    let mut manifest = v2_manifest(runtime, b"", Some(meta), None, None);
    let unsigned = manifest.to_canonical_json();
    let msg = signature::domain_separated_signed_bytes_v2(
        2,
        unsigned.as_bytes(),
        runtime,
        0,
        b"",
        Some(meta),
        0,
        None,
        0,
        None,
    );
    manifest.signature = Some(signature::sign(&[0x5Au8; 32], &msg, Some("swgt-k".into())));

    let trng = br#"{"counts":1}"#;
    let mlm = b"MLM1\x01\x00\x00\x00weights";
    let mlv = br#"{"version":1,"root_to_id":{},"pos_to_id":{},"morph_to_id":{},"slot_to_id":{}}"#;
    let swgt_a = br#"schema = "pangloss-suggest-weights/v1""#;
    let swgt_b = br#"schema = "pangloss-suggest-weights/v1" # updated"#;

    let original = write_pack_v2(
        &manifest,
        &PackV2Sections {
            runtime_payload: runtime,
            runtime_flags: 0,
            foma_payload: b"",
            meta_payload: Some(meta),
            meta_flags: 0,
            screen_payload: None,
            screen_flags: 0,
            tier0_payload: None,
            training_payload: Some(trng),
            morphlm_payload: Some(mlm),
            morphlm_vocab_payload: Some(mlv),
            speller_weights_payload: Some(swgt_a),
        },
    )
    .unwrap();
    let limits = PackLimits::untrusted_native().with_require_valid_signature(true);
    let read_orig = read_pack_with_limits(&original, limits).unwrap();
    assert_eq!(read_orig.signature_state, SignatureState::Valid);
    assert_eq!(
        read_orig.manifest.package_fingerprint,
        manifest.package_fingerprint
    );
    assert_eq!(read_orig.training_payload.as_deref(), Some(&trng[..]));
    assert_eq!(read_orig.morphlm_payload.as_deref(), Some(&mlm[..]));
    assert_eq!(read_orig.morphlm_vocab_payload.as_deref(), Some(&mlv[..]));
    assert_eq!(
        read_orig.speller_weights_payload.as_deref(),
        Some(&swgt_a[..])
    );

    // Replacing and stripping SWGT preserves signature, fingerprint, TRNG, MLM1, and MLV1.
    let replaced = replace_speller_weights_section_v2(&original, Some(swgt_b), limits).unwrap();
    let read_replaced = read_pack_with_limits(&replaced, limits).unwrap();
    assert_eq!(read_replaced.signature_state, SignatureState::Valid);
    assert_eq!(
        read_replaced.manifest.package_fingerprint,
        manifest.package_fingerprint
    );
    assert_eq!(read_replaced.training_payload.as_deref(), Some(&trng[..]));
    assert_eq!(read_replaced.morphlm_payload.as_deref(), Some(&mlm[..]));
    assert_eq!(
        read_replaced.morphlm_vocab_payload.as_deref(),
        Some(&mlv[..])
    );
    assert_eq!(
        read_replaced.speller_weights_payload.as_deref(),
        Some(&swgt_b[..])
    );

    let stripped = replace_speller_weights_section_v2(&replaced, None, limits).unwrap();
    let read_stripped = read_pack_with_limits(&stripped, limits).unwrap();
    assert_eq!(read_stripped.signature_state, SignatureState::Valid);
    assert_eq!(read_stripped.training_payload.as_deref(), Some(&trng[..]));
    assert_eq!(read_stripped.morphlm_payload.as_deref(), Some(&mlm[..]));
    assert_eq!(
        read_stripped.morphlm_vocab_payload.as_deref(),
        Some(&mlv[..])
    );
    assert_eq!(read_stripped.speller_weights_payload, None);

    // Attaching SWGT from scratch and verifying outer SHA-256 detects a flipped byte.
    let reattached = replace_speller_weights_section_v2(&stripped, Some(swgt_a), limits).unwrap();
    let mut tampered = reattached.clone();
    let swgt_pos = tampered
        .windows(swgt_a.len())
        .position(|w| w == swgt_a)
        .expect("SWGT bytes present");
    tampered[swgt_pos] ^= 0x01;
    assert_eq!(
        read_pack_with_limits(&tampered, limits),
        Err(PgPackError::DigestMismatch)
    );

    // Oversized SWGT is rejected on both read (zero-alloc) and replace.
    let manifest_bytes = manifest.to_canonical_json().into_bytes();
    let limit = DEFAULT_MAX_SPELLER_WEIGHTS_BYTES;
    let craft_swgt_len = |declared: u64| {
        let count = 3u32;
        let header_end = (V2_HEADER_PREFIX_LEN + (count as usize) * SECTION_DIR_ENTRY_LEN) as u64;
        let mut buf = Vec::new();
        buf.extend_from_slice(&MAGIC);
        buf.extend_from_slice(&2u32.to_le_bytes());
        buf.extend_from_slice(&count.to_le_bytes());
        let mnft_off = header_end;
        let runt_off = mnft_off + manifest_bytes.len() as u64;
        let swgt_off = runt_off + 1;
        for (tag, off, len) in [
            (TAG_MNFT, mnft_off, manifest_bytes.len() as u64),
            (TAG_RUNT, runt_off, 1u64),
            (TAG_SWGT, swgt_off, declared),
        ] {
            buf.extend_from_slice(&tag);
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&off.to_le_bytes());
            buf.extend_from_slice(&len.to_le_bytes());
        }
        buf.extend_from_slice(&manifest_bytes);
        buf.extend_from_slice(b"r");
        buf.extend_from_slice(&[0u8; 32]);
        buf
    };
    for profile in [PackLimits::untrusted_native(), PackLimits::untrusted_wasm()] {
        assert_eq!(
            read_pack_with_limits(&craft_swgt_len(limit + 1), profile),
            Err(PgPackError::LengthExceedsLimit {
                what: "speller weights payload",
                declared: limit + 1,
                limit,
            })
        );
    }
    let too_big = vec![b'x'; limit as usize + 1];
    assert_eq!(
        replace_speller_weights_section_v2(&stripped, Some(&too_big), limits),
        Err(PgPackError::LengthExceedsLimit {
            what: "speller weights payload",
            declared: limit + 1,
            limit,
        })
    );

    // Duplicate SWGT tag is rejected.
    let dup = raw_v2(&[
        (TAG_MNFT, 0, None, &manifest_bytes),
        (TAG_RUNT, 0, None, runtime),
        (TAG_SWGT, 0, None, swgt_a),
        (TAG_SWGT, 0, None, swgt_b),
    ]);
    assert_eq!(
        read_pack_with_limits(&dup, PackLimits::untrusted_native()),
        Err(PgPackError::DuplicateSectionTag { tag: TAG_SWGT })
    );

    // SWGT payload bytes count toward cumulative `max_total_unpacked_bytes`.
    let base_unpacked = read_stripped.total_unpacked_bytes;
    assert_eq!(
        read_orig.total_unpacked_bytes,
        base_unpacked + swgt_a.len() as u64
    );
    let mut tight = limits;
    tight.max_total_unpacked_bytes = Some(base_unpacked + swgt_a.len() as u64 - 1);
    assert!(matches!(
        read_pack_with_limits(&original, tight),
        Err(PgPackError::TotalUnpackedExceedsLimit { .. })
    ));

    // Replacing TRNG, MLM1, or MLV1 must preserve an existing SWGT section.
    let after_trng = replace_training_section_v2(&original, Some(b"{}"), limits).unwrap();
    let after_mlm = replace_morphlm_section_v2(&after_trng, Some(b"MLM1new"), limits).unwrap();
    let after_mlv =
        replace_morphlm_vocab_section_v2(&after_mlm, Some(b"{\"version\":1}"), limits).unwrap();
    let read_after = read_pack_with_limits(&after_mlv, limits).unwrap();
    assert_eq!(read_after.signature_state, SignatureState::Valid);
    assert_eq!(
        read_after.speller_weights_payload.as_deref(),
        Some(&swgt_a[..])
    );

    // Zero-byte SWGT round-trips cleanly.
    let empty_swgt = replace_speller_weights_section_v2(&original, Some(b""), limits).unwrap();
    let read_empty = read_pack_with_limits(&empty_swgt, limits).unwrap();
    assert_eq!(read_empty.speller_weights_payload.as_deref(), Some(&[][..]));

    // Exact limit succeeds on write_pack_v2; limit + 1 fails.
    let exact = vec![b'w'; limit as usize];
    let exact_pack = write_pack_v2(
        &manifest,
        &PackV2Sections {
            runtime_payload: runtime,
            runtime_flags: 0,
            foma_payload: b"",
            meta_payload: Some(meta),
            meta_flags: 0,
            screen_payload: None,
            screen_flags: 0,
            tier0_payload: None,
            training_payload: None,
            morphlm_payload: None,
            morphlm_vocab_payload: None,
            speller_weights_payload: Some(&exact),
        },
    )
    .unwrap();
    assert_eq!(
        read_pack_with_limits(&exact_pack, limits)
            .unwrap()
            .speller_weights_payload
            .as_deref(),
        Some(&exact[..])
    );
    assert_eq!(
        write_pack_v2(
            &manifest,
            &PackV2Sections {
                runtime_payload: runtime,
                runtime_flags: 0,
                foma_payload: b"",
                meta_payload: Some(meta),
                meta_flags: 0,
                screen_payload: None,
                screen_flags: 0,
                tier0_payload: None,
                training_payload: None,
                morphlm_payload: None,
                morphlm_vocab_payload: None,
                speller_weights_payload: Some(&too_big),
            },
        ),
        Err(PgPackError::LengthExceedsLimit {
            what: "speller weights payload",
            declared: limit + 1,
            limit,
        })
    );
}

#[test]
fn total_unpacked_limit_defaults_and_overflow_safety() {
    let wasm = PackLimits::untrusted_wasm();
    assert_eq!(wasm.max_total_unpacked_bytes, Some(128 * 1024 * 1024));
    assert!(
        wasm.max_total_unpacked_bytes.unwrap()
            < wasm.version.max_runtime_payload_bytes
                + wasm.version.max_meta_bytes
                + wasm.version.max_screen_bytes
    );
    assert_eq!(
        PackLimits::untrusted_native().max_total_unpacked_bytes,
        Some(384 * 1024 * 1024)
    );
    assert_eq!(PackLimits::trusted_v1().max_total_unpacked_bytes, None);
    assert_eq!(PackLimits::trusted_v2().max_total_unpacked_bytes, None);

    assert_eq!(
        add_unpacked_checked(u64::MAX - 5, 10, Some(u64::MAX)),
        Err(PgPackError::LengthOverflow)
    );
    assert_eq!(
        add_unpacked_checked(u64::MAX - 5, 10, None),
        Err(PgPackError::LengthOverflow)
    );
    assert_eq!(
        add_unpacked_checked(100, 50, Some(149)),
        Err(PgPackError::TotalUnpackedExceedsLimit {
            declared: 150,
            limit: 149,
        })
    );
}

#[test]
fn v2_uncompressed_total_unpacked_rejected_before_digest() {
    let runtime = vec![b'r'; 200];
    let meta = vec![b'm'; 200];
    let screen = vec![b's'; 200];
    let manifest_bytes = v2_manifest(&runtime, b"", Some(&meta), Some(&screen), None)
        .to_canonical_json()
        .into_bytes();
    let mut pack = raw_v2(&[
        (TAG_MNFT, 0, None, &manifest_bytes),
        (TAG_RUNT, 0, None, &runtime),
        (TAG_META, 0, None, &meta),
        (TAG_SCRN, 0, None, &screen),
    ]);
    // Corrupt the digest so rejection proves the limit fires before digest verification.
    let last = pack.len() - 1;
    pack[last] ^= 0xff;

    let sum = (manifest_bytes.len() + runtime.len() + meta.len() + screen.len()) as u64;
    let mut limits = PackLimits::trusted_v2();
    limits.version.max_runtime_payload_bytes = 500;
    limits.version.max_meta_bytes = 500;
    limits.version.max_screen_bytes = 500;
    limits.max_total_unpacked_bytes = Some(sum - 1);

    assert_eq!(
        read_pack_with_limits(&pack, limits),
        Err(PgPackError::TotalUnpackedExceedsLimit {
            declared: sum,
            limit: sum - 1,
        })
    );

    // v1 enforces the same pre-digest total unpacked check.
    let v1_runtime = vec![b'r'; 300];
    let v1_foma = vec![b'f'; 300];
    let v1_manifest = PackManifest {
        package_fingerprint: fingerprint_hex(&v1_runtime, &v1_foma),
        ..v2_manifest(&v1_runtime, &v1_foma, None, None, None)
    };
    let mut v1_pack = write_pack_v1(&v1_manifest, &v1_runtime, &v1_foma).unwrap();
    let v1_last = v1_pack.len() - 1;
    v1_pack[v1_last] ^= 0xff;
    let v1_sum = (v1_manifest.to_canonical_json().len() + v1_runtime.len() + v1_foma.len()) as u64;
    limits.max_total_unpacked_bytes = Some(v1_sum - 1);
    assert_eq!(
        read_pack_with_limits(&v1_pack, limits),
        Err(PgPackError::TotalUnpackedExceedsLimit {
            declared: v1_sum,
            limit: v1_sum - 1,
        })
    );
}

#[cfg(feature = "foma-gzip-check")]
#[test]
fn v2_gzip_total_unpacked_rejects_sum_over_limit_when_sections_fit() {
    use std::io::Write;
    let gzip = |data: &[u8]| {
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        enc.write_all(data).unwrap();
        enc.finish().unwrap()
    };
    let raw_runtime = vec![b'a'; 32 * 1024];
    let raw_meta = vec![b'b'; 32 * 1024];
    let raw_screen = vec![b'c'; 32 * 1024];
    let gz_runtime = gzip(&raw_runtime);
    let gz_meta = gzip(&raw_meta);
    let gz_screen = gzip(&raw_screen);

    let manifest = v2_manifest(&gz_runtime, b"", Some(&gz_meta), Some(&gz_screen), None);
    let manifest_len = manifest.to_canonical_json().len() as u64;
    let pack = write_pack_v2(
        &manifest,
        &PackV2Sections {
            runtime_payload: &gz_runtime,
            runtime_flags: SECTION_FLAG_GZIP,
            foma_payload: b"",
            meta_payload: Some(&gz_meta),
            meta_flags: SECTION_FLAG_GZIP,
            screen_payload: Some(&gz_screen),
            screen_flags: SECTION_FLAG_GZIP,
            tier0_payload: None,
            training_payload: None,
            morphlm_payload: None,
            morphlm_vocab_payload: None,
            speller_weights_payload: None,
        },
    )
    .unwrap();
    let expected_unpacked =
        manifest_len + (raw_runtime.len() + raw_meta.len() + raw_screen.len()) as u64;

    let mut limits = PackLimits::untrusted_wasm();
    limits.version.max_runtime_payload_bytes = 40 * 1024;
    limits.version.max_meta_bytes = 40 * 1024;
    limits.version.max_screen_bytes = 40 * 1024;
    limits.max_foma_uncompressed_bytes = Some(40 * 1024);
    limits.max_foma_compression_ratio = None;
    limits.max_total_unpacked_bytes = Some(expected_unpacked);

    let read = read_pack_with_limits(&pack, limits).expect("exact boundary must pass");
    assert_eq!(read.total_unpacked_bytes, expected_unpacked);

    limits.max_total_unpacked_bytes = Some(expected_unpacked - 1);
    let err = read_pack_with_limits(&pack, limits).expect_err("one byte over must fail");
    assert!(
        matches!(
            err,
            PgPackError::TotalUnpackedExceedsLimit { limit, .. }
                if limit == expected_unpacked - 1
        ),
        "unexpected error: {err:?}"
    );
}
