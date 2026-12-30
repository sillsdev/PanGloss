//! `.pgpack` `MLM1` inspect, gated attach, and strip driver over `pg_pack`'s v2 API.

use pg_pack::{
    read_pack_with_limits, replace_morphlm_section_v2, PackLimits, PgPackError, SignatureState,
    TAG_MLM1,
};
use serde::{Deserialize, Serialize};

use crate::gate::DeployGateVerdict;

/// Summary of a pack's optional `MLM1` section and signature state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MlmInspection {
    pub section_tag: String,
    pub container_version: u32,
    pub grammar_id: String,
    pub package_fingerprint: String,
    pub signature_state: String,
    pub present: bool,
    pub byte_len: Option<usize>,
}

/// Output of [`attach_mlm_gated`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachMlmOutcome {
    pub pack_bytes: Vec<u8>,
    pub skipped: bool,
    pub mlm1_bytes: Option<usize>,
    pub reasons: Vec<String>,
}

fn signature_state_label(state: SignatureState) -> &'static str {
    match state {
        SignatureState::Unsigned => "unsigned",
        SignatureState::Valid => "valid",
        SignatureState::Invalid => "invalid",
    }
}

fn mlm_section_tag() -> String {
    String::from_utf8_lossy(&TAG_MLM1).into_owned()
}

/// Inspects a `.pgpack` container and reports whether `MLM1` is present and its byte size.
pub fn inspect_pack_mlm(pack_bytes: &[u8]) -> Result<MlmInspection, PgPackError> {
    let read = read_pack_with_limits(pack_bytes, PackLimits::untrusted_native())?;
    let byte_len = read.morphlm_payload.as_deref().map(<[u8]>::len);
    Ok(MlmInspection {
        section_tag: mlm_section_tag(),
        container_version: read.container_version,
        grammar_id: read.manifest.grammar_id,
        package_fingerprint: read.manifest.package_fingerprint,
        signature_state: signature_state_label(read.signature_state).to_string(),
        present: byte_len.is_some(),
        byte_len,
    })
}

/// Attaches `MLM1` only on [`DeployGateVerdict::Pass`], leaving `pack_bytes` untouched on `Skip`.
///
/// Uses [`replace_morphlm_section_v2`] so `MNFT`, `package_fingerprint`, and Ed25519 signatures
/// remain intact when `MLM1` is attached or replaced.
pub fn attach_mlm_gated(
    pack_bytes: &[u8],
    mlm_payload: &[u8],
    verdict: &DeployGateVerdict,
) -> Result<AttachMlmOutcome, PgPackError> {
    match verdict {
        DeployGateVerdict::Skip { reasons } => Ok(AttachMlmOutcome {
            pack_bytes: pack_bytes.to_vec(),
            skipped: true,
            mlm1_bytes: None,
            reasons: reasons.clone(),
        }),
        DeployGateVerdict::Pass => {
            let updated = replace_morphlm_section_v2(
                pack_bytes,
                Some(mlm_payload),
                PackLimits::untrusted_native(),
            )?;
            Ok(AttachMlmOutcome {
                pack_bytes: updated,
                skipped: false,
                mlm1_bytes: Some(mlm_payload.len()),
                reasons: Vec::new(),
            })
        }
    }
}

/// Strips any `MLM1` section via [`replace_morphlm_section_v2`] while preserving signatures.
pub fn strip_mlm(pack_bytes: &[u8]) -> Result<Vec<u8>, PgPackError> {
    replace_morphlm_section_v2(pack_bytes, None, PackLimits::untrusted_native())
}

#[cfg(test)]
mod tests {
    use pg_health::health::HealthReport;
    use pg_pack::{
        fingerprint_v2_hex, read_pack_with_limits, sign, signature, write_pack_v2, PackLimits,
        PackManifest, PackV2Sections, RequiredRuntimeFeatures, SignatureState, CONTAINER_VERSION,
        MANIFEST_SCHEMA_VERSION,
    };

    use super::*;

    fn signed_minimal_v2_pack() -> Vec<u8> {
        let runtime = b"runtime-fixture";
        let foma = b"";
        let mut manifest = PackManifest {
            manifest_schema_version: MANIFEST_SCHEMA_VERSION,
            grammar_id: "pg1:train-test:0.61.0".to_string(),
            package_fingerprint: fingerprint_v2_hex(runtime, foma, None, None, None),
            required_runtime_features: RequiredRuntimeFeatures {
                payload_format_version: CONTAINER_VERSION,
                runtime_operations: vec![],
                foma_feature_level: 1,
                hc_port_semver: (0, 61, 0),
                extensions: vec![],
            },
            fst_health: HealthReport::new(vec![]),
            backend_assessments: vec![],
            license: None,
            created_by: "pg-train-test".to_string(),
            created_at: "2026-12-30T00:00:00Z".to_string(),
            text_policy: None,
            signature: None,
        };
        let unsigned_json = manifest.to_canonical_json();
        let message = signature::domain_separated_signed_bytes_v2(
            CONTAINER_VERSION,
            unsigned_json.as_bytes(),
            runtime,
            0,
            foma,
            None,
            0,
            None,
            0,
            None,
        );
        manifest.signature = Some(sign(&[7u8; 32], &message, Some("test-key".to_string())));

        write_pack_v2(&manifest, &PackV2Sections::minimal(runtime, foma)).unwrap()
    }

    #[test]
    fn round_trips_attach_skip_inspect_and_strip_preserving_signature() {
        let original = signed_minimal_v2_pack();
        let mlm_payload = b"MLM1-weights-fixture-bytes";

        let initial = inspect_pack_mlm(&original).unwrap();
        assert_eq!(initial.section_tag, "MLM1");
        assert_eq!(initial.container_version, CONTAINER_VERSION);
        assert_eq!(initial.signature_state, "valid");
        assert!(!initial.present);
        assert_eq!(initial.byte_len, None);

        let skipped = attach_mlm_gated(
            &original,
            mlm_payload,
            &DeployGateVerdict::Skip {
                reasons: vec!["delta_nll too high".to_string()],
            },
        )
        .unwrap();
        assert!(skipped.skipped);
        assert_eq!(skipped.mlm1_bytes, None);
        assert_eq!(skipped.reasons, vec!["delta_nll too high"]);
        assert_eq!(skipped.pack_bytes, original);

        let attached = attach_mlm_gated(&original, mlm_payload, &DeployGateVerdict::Pass).unwrap();
        assert!(!attached.skipped);
        assert_eq!(attached.mlm1_bytes, Some(mlm_payload.len()));
        assert!(attached.reasons.is_empty());

        let after_attach = inspect_pack_mlm(&attached.pack_bytes).unwrap();
        assert!(after_attach.present);
        assert_eq!(after_attach.byte_len, Some(mlm_payload.len()));
        assert_eq!(after_attach.signature_state, "valid");
        assert_eq!(
            after_attach.package_fingerprint,
            initial.package_fingerprint
        );

        let read_attached =
            read_pack_with_limits(&attached.pack_bytes, PackLimits::untrusted_native()).unwrap();
        assert_eq!(read_attached.signature_state, SignatureState::Valid);
        assert_eq!(
            read_attached.morphlm_payload.as_deref(),
            Some(&mlm_payload[..])
        );

        let stripped = strip_mlm(&attached.pack_bytes).unwrap();
        let after_strip = inspect_pack_mlm(&stripped).unwrap();
        assert!(!after_strip.present);
        assert_eq!(after_strip.byte_len, None);
        assert_eq!(after_strip.signature_state, "valid");
        assert_eq!(after_strip.package_fingerprint, initial.package_fingerprint);
    }

    #[test]
    fn strip_is_idempotent_when_mlm1_is_absent() {
        let original = signed_minimal_v2_pack();
        let stripped = strip_mlm(&original).unwrap();
        assert_eq!(stripped, original);
    }
}
