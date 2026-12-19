//! End-to-end `.pgpack` container v2 round-trip tests (`#138`).

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use pg_snapshot::lexicon::{Allomorph, LexEntry, Lexicon, Msa, Sense};
use pg_snapshot::morphology::{MorphType, Morphology, PartOfSpeech};
use pg_snapshot::phonology::{BoundaryMarker, Phoneme, Phonology};
use pg_snapshot::project::{Direction, Project, WritingSystem};
use pg_snapshot::{FeatureSystems, Snapshot, WsForm};
use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

fn ws_for(tag: &str, form: &str) -> WsForm {
    WsForm {
        ws: tag.to_string(),
        form: form.to_string(),
    }
}

fn stem_entry(tag: &str, id: &str, form: &str, gloss: &str) -> LexEntry {
    LexEntry {
        guid: format!("entry-{id}"),
        citation_form: vec![ws_for(tag, form)],
        lexeme_morph_type: MorphType::Stem,
        allomorphs: vec![Allomorph {
            guid: format!("allo-{id}"),
            morph_type: MorphType::Stem,
            is_abstract: false,
            forms: vec![ws_for(tag, form)],
            environments: Vec::new(),
            positions: Vec::new(),
            stem_name: None,
            inflection_classes: Vec::new(),
            ms_env_features: None,
            ms_env_part_of_speech: None,
            process: None,
        }],
        msas: vec![Msa::Stem {
            guid: format!("msa-{id}"),
            part_of_speech: Some("pos-verb".to_string()),
            inflection_class: None,
            features: None,
            exception_features: Vec::new(),
            from_parts_of_speech: Vec::new(),
            slots: Vec::new(),
        }],
        senses: vec![Sense {
            guid: format!("sense-{id}"),
            gloss: vec![ws_for("en", gloss)],
            definition: Vec::new(),
            msa: Some(format!("msa-{id}")),
        }],
        entry_refs: Vec::new(),
    }
}

fn synthetic_snapshot(tag: &str) -> Snapshot {
    let phoneme = |rep: &str| Phoneme {
        guid: format!("ph-{rep}"),
        name: rep.to_string(),
        representations: vec![ws_for(tag, rep)],
        features: None,
        basic_ipa_symbol: None,
    };
    let verb = PartOfSpeech {
        guid: "pos-verb".to_string(),
        name: "Verb".to_string(),
        abbreviation: "v".to_string(),
        children: Vec::new(),
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: Vec::new(),
        catalog_source_id: None,
        affix_templates: Vec::new(),
    };
    Snapshot::new(
        Project {
            name: "Synthetic Pack Test".to_string(),
            vernacular_writing_systems: vec![tag.to_string()],
            analysis_writing_systems: vec!["en".to_string()],
            exemplar_characters: vec![
                "k".to_string(),
                "a".to_string(),
                "l".to_string(),
                "t".to_string(),
                "o".to_string(),
            ],
            writing_systems: vec![WritingSystem {
                tag: tag.to_string(),
                direction: Some(Direction::Ltr),
                default_font: Some("Charis SIL".to_string()),
            }],
        },
        FeatureSystems::default(),
        Phonology {
            phonemes: vec![
                phoneme("k"),
                phoneme("a"),
                phoneme("l"),
                phoneme("t"),
                phoneme("o"),
            ],
            boundary_markers: vec![BoundaryMarker {
                guid: "bm-plus".to_string(),
                name: "+".to_string(),
                representations: vec![ws_for(tag, "+")],
            }],
            ..Phonology::default()
        },
        Morphology {
            parts_of_speech: vec![verb],
            ..Morphology::default()
        },
        Lexicon {
            msa_equality: None,
            entries: vec![
                stem_entry(tag, "ka", "ka", "go"),
                stem_entry(tag, "kala", "kala", "stay"),
                stem_entry(tag, "to", "to", "see"),
            ],
        },
    )
}

fn serve_session(project_path: &Path, requests: &[Value]) -> (Value, Vec<Value>) {
    let mut child = Command::new(BIN)
        .args(["serve", "--project"])
        .arg(project_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn pangloss serve");
    let mut stdin = child.stdin.take().expect("stdin");
    for req in requests {
        writeln!(stdin, "{req}").expect("write request");
    }
    writeln!(stdin, "{}", json!({"id": "bye", "op": "shutdown"})).expect("write shutdown");
    drop(stdin);

    let reader = BufReader::new(child.stdout.take().expect("stdout"));
    let mut lines: Vec<Value> = reader
        .lines()
        .map(|l| serde_json::from_str(&l.expect("line")).expect("json"))
        .collect();
    let status = child.wait().expect("wait");
    assert!(status.success(), "serve exited with {status:?}");
    let ready = lines.remove(0);
    (ready, lines)
}

#[test]
fn pack_round_trip_matches_serve_grammar_id_analyses_suggest_and_screen() {
    let dir = tempfile::tempdir().expect("tempdir");
    let snap_path = dir.path().join("grammar.json");
    std::fs::write(&snap_path, synthetic_snapshot("sen").to_json()).expect("write snapshot");

    let policy_path = dir.path().join("policy.toml");
    let policy_text = "format = \"pangloss-text-policy/v1\"\nlanguage = \"sen\"\n";
    std::fs::write(&policy_path, policy_text).expect("write policy");

    let wordlist_path = dir.path().join("words.tsv");
    std::fs::write(&wordlist_path, "ka\t10\nka\t9\nkala\t7\nnope\t5\n").expect("write wordlist");

    let key_path = dir.path().join("ed25519.key");
    std::fs::write(&key_path, "01".repeat(32)).expect("write key");

    let pack_path = dir.path().join("out.pgpack");
    let output = Command::new(BIN)
        .args(["pack"])
        .arg(&snap_path)
        .args(["--out"])
        .arg(&pack_path)
        .args(["--text-policy"])
        .arg(&policy_path)
        .args(["--tier0"])
        .arg(&wordlist_path)
        .args(["--sign-key"])
        .arg(&key_path)
        .args(["--key-id", "test-k1", "--json"])
        .output()
        .expect("run pangloss pack");
    assert!(
        output.status.success(),
        "pack failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let summary: Value = serde_json::from_slice(&output.stdout).expect("pack summary json");
    assert_eq!(summary["containerVersion"], 2);
    assert_eq!(summary["signed"], true);
    assert_eq!(summary["hasTextPolicy"], true);
    assert_eq!(summary["tier0Words"], 2);

    // Validate container directly with untrusted_native limits.
    let bytes = std::fs::read(&pack_path).expect("read pack");
    let read = pg_pack::read_pack_with_limits(&bytes, pg_pack::PackLimits::untrusted_native())
        .expect("valid v2 pack");
    assert_eq!(read.container_version, 2);
    assert_eq!(
        read.manifest
            .required_runtime_features
            .payload_format_version,
        pg_service::RUNTIME_PAYLOAD_FORMAT_VERSION
    );
    assert_eq!(read.signature_state, pg_pack::SignatureState::Valid);
    assert_eq!(read.manifest.text_policy.as_deref(), Some(policy_text));
    assert!(read.meta_payload.is_some());
    assert!(read.tier0_payload.is_some());
    #[cfg(feature = "foma-tools")]
    {
        assert_eq!(summary["screenStatus"], "built");
        assert!(
            read.screen_payload.is_some(),
            "SCRN section must be written"
        );
    }

    // Compare `serve` on source snapshot vs `serve` on `.pgpack`.
    let mut reqs = vec![
        json!({"id": "p1", "op": "parse", "word": "ka"}),
        json!({"id": "p2", "op": "parse", "word": "nope"}),
        json!({"id": "sg", "op": "suggest", "word": "ko"}),
        json!({"id": "tp", "op": "textPolicy"}),
    ];
    if cfg!(feature = "foma-tools") {
        reqs.push(json!({"id": "sc", "op": "screen", "words": ["ka", "nope"]}));
    }
    let (ready_src, resp_src) = serve_session(&snap_path, &reqs);
    let (ready_pack, resp_pack) = serve_session(&pack_path, &reqs);

    assert_eq!(ready_pack["grammarId"], ready_src["grammarId"]);
    assert_eq!(ready_pack["grammarId"], summary["grammarId"]);
    assert_eq!(ready_pack["writingSystems"], ready_src["writingSystems"]);
    assert_eq!(resp_pack[0]["analyses"], resp_src[0]["analyses"]);
    assert_eq!(resp_pack[1]["analyses"], resp_src[1]["analyses"]);
    assert_eq!(resp_pack[2]["suggestions"], resp_src[2]["suggestions"]);
    assert_eq!(resp_pack[3]["hasPgpackBaseline"], json!(true));
    #[cfg(feature = "foma-tools")]
    {
        assert_eq!(resp_pack[4]["build"]["status"], json!("built"));
        assert_eq!(resp_pack[4]["rows"], resp_src[4]["rows"]);
    }

    // Verify compressed pack round-trips identically (including SCRN when foma-tools is enabled).
    let gz_pack_path = dir.path().join("out-gz.pgpack");
    let gz_output = Command::new(BIN)
        .args(["pack"])
        .arg(&snap_path)
        .args(["--out"])
        .arg(&gz_pack_path)
        .args(["--compress", "--json"])
        .output()
        .expect("run pangloss pack --compress");
    assert!(
        gz_output.status.success(),
        "pack --compress failed: stderr={}",
        String::from_utf8_lossy(&gz_output.stderr)
    );
    let (ready_gz, resp_gz) = serve_session(&gz_pack_path, &reqs);
    assert_eq!(ready_gz["grammarId"], ready_src["grammarId"]);
    assert_eq!(resp_gz[0]["analyses"], resp_src[0]["analyses"]);
    assert_eq!(resp_gz[2]["suggestions"], resp_src[2]["suggestions"]);
    #[cfg(feature = "foma-tools")]
    {
        assert_eq!(resp_gz[4]["build"]["status"], json!("built"));
        assert_eq!(resp_gz[4]["rows"], resp_src[4]["rows"]);
    }

    // Verify `Session::open_pack` + `.with_build_limits(...)` preserves preloaded SCRN layers.
    #[cfg(feature = "foma-tools")]
    {
        let session = pg_service::Session::open_pack(
            &read,
            &pg_pack::PackLimits::untrusted_native(),
            pg_parse::EngineConfig::cli(),
        )
        .expect("Session::open_pack")
        .with_build_limits(pg_service::screen::BuildLimits::default());
        let sc = session
            .screen(&pg_cascade::Interrupt::never())
            .expect("preloaded SCRN screen survives with_build_limits");
        assert!(sc.refusal().is_none());
    }
}

#[test]
fn pack_cli_and_serve_reject_invalid_flag_and_policy_combinations() {
    let dir = tempfile::tempdir().expect("tempdir");
    let snap_a = dir.path().join("a.json");
    let snap_b = dir.path().join("b.json");
    std::fs::write(&snap_a, synthetic_snapshot("sen").to_json()).unwrap();
    std::fs::write(&snap_b, synthetic_snapshot("fra").to_json()).unwrap();

    // --no-screen --template-stage on must be rejected.
    let bad_flags = Command::new(BIN)
        .args(["pack"])
        .arg(&snap_a)
        .args(["--out"])
        .arg(dir.path().join("bad.pgpack"))
        .args(["--no-screen", "--template-stage", "on"])
        .output()
        .unwrap();
    assert!(!bad_flags.status.success());

    // Mismatched --text-policy language must be rejected at pack time.
    let bad_pol = dir.path().join("bad-pol.toml");
    std::fs::write(
        &bad_pol,
        "format = \"pangloss-text-policy/v1\"\nlanguage = \"zzz\"\n",
    )
    .unwrap();
    let bad_pack = Command::new(BIN)
        .args(["pack"])
        .arg(&snap_a)
        .args(["--out"])
        .arg(dir.path().join("bad-pol.pgpack"))
        .args(["--text-policy"])
        .arg(&bad_pol)
        .output()
        .unwrap();
    assert!(!bad_pack.status.success());

    // Conflicting embedded text_policy across two .pgpack grammars must be refused by serve.
    let pol_a = dir.path().join("pol-a.toml");
    let pol_b = dir.path().join("pol-b.toml");
    std::fs::write(
        &pol_a,
        "format = \"pangloss-text-policy/v1\"\n[normalization]\nunicode = \"nfc\"\n",
    )
    .unwrap();
    std::fs::write(
        &pol_b,
        "format = \"pangloss-text-policy/v1\"\n[normalization]\nunicode = \"none\"\n",
    )
    .unwrap();
    let pack_a = dir.path().join("a.pgpack");
    let pack_b = dir.path().join("b.pgpack");
    for (snap, pol, out) in [(&snap_a, &pol_a, &pack_a), (&snap_b, &pol_b, &pack_b)] {
        let status = Command::new(BIN)
            .args(["pack"])
            .arg(snap)
            .args(["--out"])
            .arg(out)
            .args(["--no-screen", "--text-policy"])
            .arg(pol)
            .status()
            .unwrap();
        assert!(status.success());
    }
    let conflict = Command::new(BIN)
        .args(["serve", "--grammar"])
        .arg(&pack_a)
        .args(["--grammar"])
        .arg(&pack_b)
        .output()
        .unwrap();
    assert!(
        !conflict.status.success(),
        "serve must refuse conflicting multi-pack text_policy"
    );
    let stdout = String::from_utf8_lossy(&conflict.stdout);
    assert!(
        stdout.contains("conflicting embedded text_policy"),
        "expected conflict fatal message, got: {stdout}"
    );

    // Passing --text-policy override must resolve conflicting embedded pack policies.
    let override_pol = dir.path().join("override.toml");
    std::fs::write(
        &override_pol,
        "format = \"pangloss-text-policy/v1\"\n[normalization]\nunicode = \"nfc\"\n",
    )
    .unwrap();
    let mut resolved = Command::new(BIN)
        .args(["serve", "--grammar"])
        .arg(&pack_a)
        .args(["--grammar"])
        .arg(&pack_b)
        .args(["--text-policy"])
        .arg(&override_pol)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn serve with override");
    let mut stdin = resolved.stdin.take().unwrap();
    writeln!(stdin, "{}", json!({"id": "bye", "op": "shutdown"})).unwrap();
    drop(stdin);
    let resolved_status = resolved.wait().unwrap();
    assert!(
        resolved_status.success(),
        "serve with --text-policy override must succeed over conflicting packs"
    );
}
