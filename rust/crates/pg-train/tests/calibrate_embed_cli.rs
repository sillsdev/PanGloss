//! End-to-end subprocess CLI tests for `pg-train calibrate-weights --embed-swgt` and `select-morphlm`.

use std::fs;
use std::process::Command;

use pg_health::health::HealthReport;
use pg_pack::{
    fingerprint_v2_hex, read_pack_with_limits, sign, signature, write_pack_v2, PackLimits,
    PackManifest, PackV2Sections, RequiredRuntimeFeatures, SignatureState, CONTAINER_VERSION,
    MANIFEST_SCHEMA_VERSION,
};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_pg-train")
}

fn signed_v2_pack() -> Vec<u8> {
    let rt = b"rt";
    let foma = b"";
    let meta =
        br#"{"semanticHash":"abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789"}"#;
    let screen = b"scrn";
    let tier0 = b"t0ac";
    let mut manifest = PackManifest {
        manifest_schema_version: MANIFEST_SCHEMA_VERSION,
        grammar_id: "pg1:subproc-swgt:0.67.0".to_owned(),
        package_fingerprint: fingerprint_v2_hex(rt, foma, Some(meta), Some(screen), Some(tier0)),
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
        created_by: "pg-train-it".to_owned(),
        created_at: "2027-01-01T00:00:00Z".to_owned(),
        text_policy: None,
        signature: None,
    };
    let seed = [0x33u8; 32];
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
    write_pack_v2(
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
            training_payload: Some(b"trng"),
            morphlm_payload: Some(b"mlm1"),
            morphlm_vocab_payload: Some(b"mlv1"),
            speller_weights_payload: None,
        },
    )
    .unwrap()
}

#[test]
fn calibrate_weights_embed_swgt_subprocess_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let pack_in = dir.path().join("in.pgpack");
    let pack_out = dir.path().join("out.pgpack");
    let feat = dir.path().join("feat.jsonl");
    let report = dir.path().join("report.json");
    fs::write(&pack_in, signed_v2_pack()).unwrap();
    let line = r#"{"schema":"pangloss.speller_bench.features/v1","group":"swh","category":"ctx_200","candidates":[{"is_gold":true,"edits":1,"lm_nll":0.2},{"is_gold":false,"edits":1,"lm_nll":2.5}]}"#;
    fs::write(&feat, format!("{line}\n").repeat(25)).unwrap();

    let output = Command::new(bin())
        .args([
            "calibrate-weights",
            "--features",
            feat.to_str().unwrap(),
            "--min-dev",
            "10",
            "--embed-swgt",
            pack_in.to_str().unwrap(),
            "--embed-out",
            pack_out.to_str().unwrap(),
            "--report",
            report.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr={} stdout={}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let summary: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(summary["embedded_swgt"], true);

    let read = read_pack_with_limits(
        &fs::read(&pack_out).unwrap(),
        PackLimits::untrusted_native(),
    )
    .unwrap();
    assert_eq!(read.signature_state, SignatureState::Valid);
    assert!(read.meta_payload.is_some());
    assert_eq!(read.screen_payload.as_deref(), Some(&b"scrn"[..]));
    assert_eq!(read.tier0_payload.as_deref(), Some(&b"t0ac"[..]));
    assert_eq!(read.training_payload.as_deref(), Some(&b"trng"[..]));
    assert_eq!(read.morphlm_payload.as_deref(), Some(&b"mlm1"[..]));
    assert_eq!(read.morphlm_vocab_payload.as_deref(), Some(&b"mlv1"[..]));
    let swgt = std::str::from_utf8(read.speller_weights_payload.as_deref().unwrap()).unwrap();
    assert!(swgt.contains("format = \"pangloss-suggest-weights/v1\""));
}

#[test]
fn select_morphlm_subprocess_selects_winner_and_emits_toml() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("base.json");
    let c1 = dir.path().join("c1.json");
    let c2 = dir.path().join("c2.json");
    let out_json = dir.path().join("decision.json");
    let out_toml = dir.path().join("morphlm.toml");
    fs::write(
        &base,
        r#"{"lang":"tur","lmUnitsPerNat":0.0,"contextual":{"contextual":{"count":200,"top1Pct":88.0,"top5Pct":98.5,"latencyP50Ms":50.0}}}"#,
    )
    .unwrap();
    fs::write(
        &c1,
        r#"{"lang":"tur","lmUnitsPerNat":0.5,"lmAffixWeight":0.2,"contextual":{"contextual":{"count":200,"top1Pct":91.0,"top5Pct":99.0,"latencyP50Ms":51.0}}}"#,
    )
    .unwrap();
    fs::write(
        &c2,
        r#"{"lang":"tur","lmUnitsPerNat":2.0,"contextual":{"contextual":{"count":200,"top1Pct":95.0,"top5Pct":99.5,"latencyP50Ms":52.0}},"addedWordStress":{"vouchedHijack":{"cases":10,"hijackTop1":1}}}"#,
    )
    .unwrap();

    let output = Command::new(bin())
        .args([
            "select-morphlm",
            "--baseline",
            base.to_str().unwrap(),
            "--candidate",
            c1.to_str().unwrap(),
            "--candidate",
            c2.to_str().unwrap(),
            "--out-json",
            out_json.to_str().unwrap(),
            "--out-toml",
            out_toml.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr={} stdout={}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let decision: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(decision["selected_baseline"], false);
    assert_eq!(decision["selected_params"]["lm_units_per_nat"], 0.5);
    assert!(out_json.exists());
    let toml = fs::read_to_string(&out_toml).unwrap();
    assert!(toml.contains("[morphlm]"));
    assert!(toml.contains("lm_units_per_nat = 0.5"));
    assert!(toml.contains("affix_weight = 0.2"));
}
