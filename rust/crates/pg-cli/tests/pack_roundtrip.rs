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
                exemplar: Some(vec![
                    "k".into(),
                    "a".into(),
                    "l".into(),
                    "t".into(),
                    "o".into(),
                ]),
                auxiliary: Some(vec!["q".into()]),
                punctuation: Some(vec![",".into(), ".".into()]),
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
            homograph_numbers: Default::default(),
            missing_lexeme_forms: Default::default(),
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
    reqs.push(json!({"id": "sc", "op": "screen", "words": ["ka", "nope"]}));
    reqs.push(
        json!({"id": "ls", "op": "lexiconSearch", "query": "ka", "entryGuids": ["entry-ka"]}),
    );
    reqs.push(json!({"id": "le", "op": "lexiconEntry", "entryIds": ["entry-ka"]}));
    reqs.push(json!({"id": "sr", "op": "lexiconSuppliedRoots", "class": "v"}));
    let (ready_src, resp_src) = serve_session(&snap_path, &reqs);
    let (ready_pack, resp_pack) = serve_session(&pack_path, &reqs);

    assert_eq!(ready_pack["grammarId"], ready_src["grammarId"]);
    assert_eq!(ready_pack["grammarId"], summary["grammarId"]);
    assert_eq!(ready_pack["writingSystems"], ready_src["writingSystems"]);
    assert_eq!(
        ready_pack["writingSystems"]["vernacular"][0]["exemplar"],
        json!(["k", "a", "l", "t", "o"])
    );
    assert_eq!(
        ready_pack["writingSystems"]["vernacular"][0]["auxiliary"],
        json!(["q"])
    );
    assert_eq!(
        ready_pack["writingSystems"]["vernacular"][0]["punctuation"],
        json!([",", "."])
    );
    assert_eq!(resp_pack[0]["analyses"], resp_src[0]["analyses"]);
    assert_eq!(resp_pack[1]["analyses"], resp_src[1]["analyses"]);
    assert_eq!(resp_pack[2]["suggestions"], resp_src[2]["suggestions"]);
    assert_eq!(resp_pack[3]["hasPgpackBaseline"], json!(true));
    {
        assert_eq!(resp_pack[4]["build"]["status"], json!("built"));
        assert_eq!(resp_pack[4]["rows"], resp_src[4]["rows"]);
    }
    assert_eq!(resp_pack[5]["rows"], resp_src[5]["rows"]);
    assert_eq!(resp_pack[5]["rows"][0]["lexemeForm"], json!("ka"));
    assert_eq!(resp_pack[6]["entries"], resp_src[6]["entries"]);
    assert_eq!(resp_pack[6]["entries"][0]["id"], json!("entry-ka"));
    assert_eq!(resp_pack[6]["entries"][0]["msas"][0]["kind"], json!("stem"));
    assert_eq!(
        resp_pack[6]["entries"][0]["senses"][0]["posAbbr"],
        json!({"en": "v"})
    );
    assert_eq!(resp_pack[7]["complete"], json!(true));
    assert_eq!(resp_pack[7]["ids"], resp_src[7]["ids"]);

    // Verify compressed pack round-trips identically (including SCRN).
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
    {
        assert_eq!(resp_gz[4]["build"]["status"], json!("built"));
        assert_eq!(resp_gz[4]["rows"], resp_src[4]["rows"]);
    }
    assert_eq!(resp_gz[5]["rows"], resp_src[5]["rows"]);
    assert_eq!(resp_gz[6]["entries"], resp_src[6]["entries"]);

    // Verify `Session::open_pack` + `.with_build_limits(...)` preserves preloaded SCRN layers.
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

fn training_snapshot(tag: &str, gloss_ka: &str, include_extra_stem: bool) -> Snapshot {
    let mut snap = synthetic_snapshot(tag);
    let mut entries = vec![
        stem_entry(tag, "kal", "kal", gloss_ka),
        stem_entry(tag, "tal", "tal", "walk"),
    ];
    if include_extra_stem {
        entries.push(stem_entry(tag, "tok", "tok", "speak"));
    }
    snap.lexicon.entries = entries;
    snap
}

fn run_morpheme_stats(snap_path: &Path, texts: &[&Path], out_path: &Path) {
    let mut cmd = Command::new(BIN);
    cmd.arg("morpheme-stats").arg(snap_path);
    for text in texts {
        cmd.arg(text);
    }
    cmd.args(["--out"]).arg(out_path);
    let output = cmd.output().expect("run pangloss morpheme-stats");
    assert!(
        output.status.success(),
        "morpheme-stats failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn pack_training_counts_roundtrip_and_suggest_ranking() {
    let dir = tempfile::tempdir().expect("tempdir");
    let snap_path = dir.path().join("grammar.json");
    std::fs::write(&snap_path, training_snapshot("sen", "go", true).to_json())
        .expect("write snapshot");

    // Many texts contain `tal` while `kal` is rare, so training counts favor `tal` over `kal`.
    let mut text_paths = Vec::new();
    for i in 0..8 {
        let p = dir.path().join(format!("t{i}.txt"));
        let body = if i == 0 { "tal kal\n" } else { "tal tal\n" };
        std::fs::write(&p, body).expect("write text");
        text_paths.push(p);
    }
    let text_refs: Vec<&Path> = text_paths.iter().map(std::path::PathBuf::as_path).collect();
    let stats_path = dir.path().join("stats.json");
    run_morpheme_stats(&snap_path, &text_refs, &stats_path);

    let key_path = dir.path().join("ed25519.key");
    std::fs::write(&key_path, "07".repeat(32)).expect("write key");

    let pack_without = dir.path().join("no-trng.pgpack");
    let status = Command::new(BIN)
        .args(["pack"])
        .arg(&snap_path)
        .args(["--out"])
        .arg(&pack_without)
        .args(["--no-screen"])
        .status()
        .expect("pack without trng");
    assert!(status.success());

    let (ready_without, _) = serve_session(&pack_without, &[]);
    assert!(
        ready_without.get("trainingCounts").is_none(),
        "ready.trainingCounts must be omitted when TRNG is absent: {ready_without}"
    );

    let pack_with = dir.path().join("with-trng.pgpack");
    let pack_out = Command::new(BIN)
        .args(["pack"])
        .arg(&snap_path)
        .args(["--out"])
        .arg(&pack_with)
        .args(["--training-counts"])
        .arg(&stats_path)
        .args(["--corpus-name", "Synthetic Corpus"])
        .args(["--corpus-rights", "CC0-1.0"])
        .args(["--sign-key"])
        .arg(&key_path)
        .args(["--key-id", "pub-k1", "--no-screen", "--json"])
        .output()
        .expect("pack with trng");
    assert!(
        pack_out.status.success(),
        "pack with trng failed: stderr={}",
        String::from_utf8_lossy(&pack_out.stderr)
    );
    let summary: Value = serde_json::from_slice(&pack_out.stdout).expect("pack json");
    assert_eq!(summary["hasTrainingCounts"], json!(true));
    assert_eq!(summary["trainingInventoryMatch"], json!(true));
    assert!(summary["sections"]["trainingBytes"].as_u64().unwrap_or(0) > 0);
    assert_eq!(summary["signed"], json!(true));

    let packed_bytes = std::fs::read(&pack_with).expect("read packed");
    let read_pack =
        pg_pack::read_pack_with_limits(&packed_bytes, pg_pack::PackLimits::untrusted_native())
            .expect("read pack v2");
    assert_eq!(read_pack.signature_state, pg_pack::SignatureState::Valid);
    assert!(read_pack.training_payload.is_some());

    // Serve loads TRNG automatically, reports ready.trainingCounts, and ranks `tal` ahead of `kal`.
    let (ready_with, replies) = serve_session(
        &pack_with,
        &[json!({
            "id": "s1",
            "op": "suggest",
            "word": "gal",
            "maxSuggestions": 5,
            "maxEdits": 1
        })],
    );
    let tc = &ready_with["trainingCounts"];
    assert_eq!(tc["status"], json!("loaded"));
    assert_eq!(tc["origin"], json!("pack"));
    assert_eq!(tc["source"]["corpusName"], json!("Synthetic Corpus"));
    assert_eq!(tc["source"]["rights"], json!("CC0-1.0"));
    assert_eq!(tc["source"]["wordTotal"], json!(16));
    assert_eq!(tc["source"]["parseRate"], json!(1.0));
    assert!(tc["source"]["sha256"]
        .as_str()
        .is_some_and(|s| s.len() == 64));
    assert!(tc.get("mismatch").is_none());

    let suggestions = replies[0]["results"][0]["suggestions"]
        .as_array()
        .unwrap_or_else(|| panic!("expected suggestions in {:?}", replies[0]));
    let tal_idx = suggestions
        .iter()
        .position(|s| s["word"] == "tal")
        .expect("tal suggested");
    let kal_idx = suggestions
        .iter()
        .position(|s| s["word"] == "kal")
        .expect("kal suggested");
    assert!(
        tal_idx < kal_idx,
        "expected training-frequent 'tal' before 'kal': {suggestions:?}"
    );
    let tal_cost = suggestions[tal_idx]["cost"].as_f64().unwrap();
    let kal_cost = suggestions[kal_idx]["cost"].as_f64().unwrap();
    assert!(
        tal_cost < kal_cost,
        "expected tal cost ({tal_cost}) < kal cost ({kal_cost})"
    );
}

#[test]
fn attach_training_counts_preserves_signature_and_handles_edits_and_mismatch() {
    let dir = tempfile::tempdir().expect("tempdir");
    let snap_v1 = dir.path().join("v1.json");
    std::fs::write(&snap_v1, training_snapshot("sen", "go", true).to_json()).expect("write v1");

    let text = dir.path().join("corpus.txt");
    std::fs::write(&text, "tal tal kal\n").expect("write corpus");
    let stats_path = dir.path().join("stats.json");
    run_morpheme_stats(&snap_v1, &[&text], &stats_path);

    let key_path = dir.path().join("ed25519.key");
    std::fs::write(&key_path, "09".repeat(32)).expect("write key");

    // Sign base pack without TRNG.
    let base_pack = dir.path().join("base.pgpack");
    let status = Command::new(BIN)
        .args(["pack"])
        .arg(&snap_v1)
        .args(["--out"])
        .arg(&base_pack)
        .args(["--sign-key"])
        .arg(&key_path)
        .args(["--key-id", "publisher-1", "--no-screen"])
        .status()
        .expect("pack base");
    assert!(status.success());

    // Refuse invalid flag combos.
    let bad_no_trng = Command::new(BIN)
        .args(["pack"])
        .arg(&base_pack)
        .args(["--out"])
        .arg(dir.path().join("x.pgpack"))
        .output()
        .expect("run bad attach");
    assert!(!bad_no_trng.status.success());

    let bad_mix = Command::new(BIN)
        .args(["pack"])
        .arg(&base_pack)
        .args(["--out"])
        .arg(dir.path().join("x.pgpack"))
        .args(["--training-counts"])
        .arg(&stats_path)
        .args(["--no-screen"])
        .output()
        .expect("run bad attach mix");
    assert!(!bad_mix.status.success());

    let bad_meta = Command::new(BIN)
        .args(["pack"])
        .arg(&snap_v1)
        .args(["--out"])
        .arg(dir.path().join("x.pgpack"))
        .args(["--corpus-name", "Orphan"])
        .output()
        .expect("run bad meta");
    assert!(!bad_meta.status.success());

    // Attach TRNG in-place preserving signature and package_fingerprint.
    let attached_pack = dir.path().join("attached.pgpack");
    let attach_out = Command::new(BIN)
        .args(["pack"])
        .arg(&base_pack)
        .args(["--out"])
        .arg(&attached_pack)
        .args(["--training-counts"])
        .arg(&stats_path)
        .args(["--corpus-name", "Added Corpus"])
        .args(["--corpus-rights", "CC-BY-4.0"])
        .args(["--json"])
        .output()
        .expect("attach trng");
    assert!(
        attach_out.status.success(),
        "attach failed: stderr={}",
        String::from_utf8_lossy(&attach_out.stderr)
    );
    let base_bytes = std::fs::read(&base_pack).unwrap();
    let attached_bytes = std::fs::read(&attached_pack).unwrap();
    let limits = pg_pack::PackLimits::untrusted_native().with_require_valid_signature(true);
    let base_read = pg_pack::read_pack_with_limits(&base_bytes, limits).unwrap();
    let attached_read = pg_pack::read_pack_with_limits(&attached_bytes, limits).unwrap();
    assert_eq!(
        attached_read.signature_state,
        pg_pack::SignatureState::Valid
    );
    assert_eq!(
        attached_read.manifest.package_fingerprint,
        base_read.manifest.package_fingerprint
    );
    let (ready_attached, _) = serve_session(&attached_pack, &[]);
    assert_eq!(ready_attached["trainingCounts"]["status"], json!("loaded"));
    assert_eq!(ready_attached["trainingCounts"]["origin"], json!("pack"));

    // Grammar edit that leaves inventory alone (gloss change -> new grammarId, same inventoryDigest) keeps counts valid!
    let snap_gloss_edit = dir.path().join("gloss-edit.json");
    std::fs::write(
        &snap_gloss_edit,
        training_snapshot("sen", "move", true).to_json(),
    )
    .unwrap();
    let pack_gloss_edit = dir.path().join("gloss-edit.pgpack");
    let status = Command::new(BIN)
        .args(["pack"])
        .arg(&snap_gloss_edit)
        .args(["--out"])
        .arg(&pack_gloss_edit)
        .args(["--training-counts"])
        .arg(&stats_path)
        .args(["--no-screen"])
        .status()
        .unwrap();
    assert!(status.success());
    let (ready_gloss, _) = serve_session(&pack_gloss_edit, &[]);
    assert_eq!(ready_gloss["trainingCounts"]["status"], json!("loaded"));

    // Grammar edit that removes a morpheme (different inventoryDigest & grammarId) reports mismatch cleanly without crashing.
    let snap_removed = dir.path().join("removed.json");
    std::fs::write(
        &snap_removed,
        training_snapshot("sen", "go", false).to_json(),
    )
    .unwrap();
    let pack_removed = dir.path().join("removed.pgpack");
    let status = Command::new(BIN)
        .args(["pack"])
        .arg(&snap_removed)
        .args(["--out"])
        .arg(&pack_removed)
        .args(["--no-screen"])
        .status()
        .unwrap();
    assert!(status.success());
    let pack_removed_with_stale = dir.path().join("removed-stale.pgpack");
    let attach_stale = Command::new(BIN)
        .args(["pack"])
        .arg(&pack_removed)
        .args(["--out"])
        .arg(&pack_removed_with_stale)
        .args(["--training-counts"])
        .arg(&stats_path)
        .args(["--json"])
        .output()
        .unwrap();
    assert!(attach_stale.status.success());
    let stale_summary: Value = serde_json::from_slice(&attach_stale.stdout).unwrap();
    assert_eq!(stale_summary["trainingInventoryMatch"], json!(false));

    let (ready_stale, _) = serve_session(&pack_removed_with_stale, &[]);
    assert_eq!(ready_stale["trainingCounts"]["status"], json!("mismatch"));
    assert_eq!(
        ready_stale["trainingCounts"]["mismatch"]["reason"],
        json!("inventory_digest")
    );
    assert!(ready_stale["trainingCounts"]["mismatch"]["documentDigest"].is_string());
    assert!(ready_stale["trainingCounts"]["mismatch"]["grammarDigest"].is_string());
    assert!(ready_stale["trainingCounts"]["mismatch"]["documentGrammarId"].is_string());
    assert_eq!(
        ready_stale["trainingCounts"]["mismatch"]["grammarId"],
        ready_stale["grammarId"]
    );

    // Corrupted statsSha256 inside TRNG fails gracefully and reports status == "ignored".
    let mut env: Value = serde_json::from_slice(attached_read.training_payload.as_deref().unwrap())
        .expect("trng json");
    env["statsSha256"] = json!("0".repeat(64));
    let corrupt_trng = serde_json::to_vec(&env).unwrap();
    let corrupt_bytes = pg_pack::replace_training_section_v2(
        &base_bytes,
        Some(&corrupt_trng),
        pg_pack::PackLimits::untrusted_native(),
    )
    .unwrap();
    let corrupt_pack = dir.path().join("corrupt-trng.pgpack");
    std::fs::write(&corrupt_pack, &corrupt_bytes).unwrap();
    let (ready_corrupt, _) = serve_session(&corrupt_pack, &[]);
    assert_eq!(ready_corrupt["trainingCounts"]["status"], json!("ignored"));
    assert_eq!(
        ready_corrupt["trainingCounts"]["mismatch"]["reason"],
        json!("sha256_mismatch")
    );

    // True in-place attach (`--out` equal to input path) preserves SignatureState::Valid.
    let inplace_pack = dir.path().join("inplace.pgpack");
    std::fs::copy(&base_pack, &inplace_pack).unwrap();
    let inplace_out = Command::new(BIN)
        .args(["pack"])
        .arg(&inplace_pack)
        .args(["--out"])
        .arg(&inplace_pack)
        .args(["--training-counts"])
        .arg(&stats_path)
        .output()
        .unwrap();
    assert!(
        inplace_out.status.success(),
        "in-place attach failed: stderr={}",
        String::from_utf8_lossy(&inplace_out.stderr)
    );
    let inplace_bytes = std::fs::read(&inplace_pack).unwrap();
    let inplace_read = pg_pack::read_pack_with_limits(&inplace_bytes, limits).unwrap();
    assert_eq!(inplace_read.signature_state, pg_pack::SignatureState::Valid);
    assert!(inplace_read.training_payload.is_some());

    // Attaching TRNG to a pack whose RUNT payload is corrupt JSON must fail loudly (never silently).
    let bad_runt = b"{not-valid-runt-json";
    let bad_meta = b"{}";
    let bad_manifest = pg_pack::PackManifest {
        manifest_schema_version: pg_pack::MANIFEST_SCHEMA_VERSION,
        grammar_id: "pg1:0000:none:0.47.0+0".to_string(),
        package_fingerprint: pg_pack::fingerprint_v2_hex(bad_runt, b"", Some(bad_meta), None, None),
        required_runtime_features: pg_pack::RequiredRuntimeFeatures {
            payload_format_version: pg_service::RUNTIME_PAYLOAD_FORMAT_VERSION,
            runtime_operations: vec![],
            foma_feature_level: 1,
            hc_port_semver: (0, 47, 0),
            extensions: vec![],
        },
        fst_health: pg_health::health::HealthReport::new(vec![]),
        backend_assessments: vec![],
        license: None,
        created_by: "test".to_string(),
        created_at: String::new(),
        text_policy: None,
        signature: None,
    };
    let corrupt_runt_pack_bytes = pg_pack::write_pack_v2(
        &bad_manifest,
        &pg_pack::PackV2Sections {
            runtime_payload: bad_runt,
            runtime_flags: 0,
            foma_payload: b"",
            meta_payload: Some(bad_meta),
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
    let corrupt_runt_pack = dir.path().join("corrupt-runt.pgpack");
    std::fs::write(&corrupt_runt_pack, &corrupt_runt_pack_bytes).unwrap();
    let bad_attach = Command::new(BIN)
        .args(["pack"])
        .arg(&corrupt_runt_pack)
        .args(["--out"])
        .arg(dir.path().join("corrupt-out.pgpack"))
        .args(["--training-counts"])
        .arg(&stats_path)
        .output()
        .unwrap();
    assert!(
        !bad_attach.status.success(),
        "attaching TRNG to a corrupt-RUNT pack must fail"
    );
    let stderr = String::from_utf8_lossy(&bad_attach.stderr);
    assert!(
        stderr.contains("invalid input .pgpack payload"),
        "expected clear payload error, got: {stderr}"
    );
}

#[test]
fn multi_grammar_training_counts_and_runtime_override_clear() {
    let dir = tempfile::tempdir().expect("tempdir");

    // Slot 0 (`sen`): no TRNG.
    let snap_a = dir.path().join("a.json");
    std::fs::write(&snap_a, training_snapshot("sen", "go", true).to_json()).unwrap();
    let pack_a = dir.path().join("a.pgpack");
    let status = Command::new(BIN)
        .args(["pack"])
        .arg(&snap_a)
        .args(["--out"])
        .arg(&pack_a)
        .args(["--no-screen"])
        .status()
        .unwrap();
    assert!(status.success());

    // Slot 1 (`tam`): TRNG favoring `tal` over `kal`.
    let snap_b = dir.path().join("b.json");
    std::fs::write(&snap_b, training_snapshot("tam", "go", true).to_json()).unwrap();
    let mut tal_texts = Vec::new();
    for i in 0..8 {
        let p = dir.path().join(format!("tal-{i}.txt"));
        std::fs::write(&p, if i == 0 { "tal kal\n" } else { "tal tal\n" }).unwrap();
        tal_texts.push(p);
    }
    let tal_refs: Vec<&Path> = tal_texts.iter().map(std::path::PathBuf::as_path).collect();
    let tal_stats = dir.path().join("tal-stats.json");
    run_morpheme_stats(&snap_b, &tal_refs, &tal_stats);

    let pack_b = dir.path().join("b.pgpack");
    let status = Command::new(BIN)
        .args(["pack"])
        .arg(&snap_b)
        .args(["--out"])
        .arg(&pack_b)
        .args(["--training-counts"])
        .arg(&tal_stats)
        .args(["--corpus-name", "Tam Corpus"])
        .args(["--no-screen"])
        .status()
        .unwrap();
    assert!(status.success());

    // Alternate counts favoring `kal` over `tal` for runtime override.
    let mut kal_texts = Vec::new();
    for i in 0..8 {
        let p = dir.path().join(format!("kal-{i}.txt"));
        std::fs::write(&p, if i == 0 { "kal tal\n" } else { "kal kal\n" }).unwrap();
        kal_texts.push(p);
    }
    let kal_refs: Vec<&Path> = kal_texts.iter().map(std::path::PathBuf::as_path).collect();
    let kal_stats = dir.path().join("kal-stats.json");
    run_morpheme_stats(&snap_b, &kal_refs, &kal_stats);

    let mut child = Command::new(BIN)
        .args(["serve", "--grammar"])
        .arg(&pack_a)
        .args(["--grammar"])
        .arg(&pack_b)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn multi-grammar serve");
    let mut stdin = child.stdin.take().unwrap();
    let requests = [
        json!({"id": "s0", "op": "suggest", "word": "gal", "languages": ["tam"], "maxEdits": 1}),
        json!({"id": "ov", "op": "morphemeStats", "language": "tam", "path": kal_stats}),
        json!({"id": "s1", "op": "suggest", "word": "gal", "languages": ["tam"], "maxEdits": 1}),
        json!({"id": "cl", "op": "morphemeStats", "language": "tam", "clear": true}),
        json!({"id": "s2", "op": "suggest", "word": "gal", "languages": ["tam"], "maxEdits": 1}),
        json!({"id": "bye", "op": "shutdown"}),
    ];
    for req in &requests {
        writeln!(stdin, "{req}").unwrap();
    }
    drop(stdin);

    let reader = BufReader::new(child.stdout.take().unwrap());
    let lines: Vec<Value> = reader
        .lines()
        .map(|l| serde_json::from_str(&l.unwrap()).unwrap())
        .collect();
    assert!(child.wait().unwrap().success());

    let ready = &lines[0];
    assert!(
        ready.get("trainingCounts").is_none(),
        "primary slot 0 has no TRNG so ready.trainingCounts must be omitted: {ready}"
    );
    let grammars = ready["grammars"].as_array().expect("ready.grammars");
    assert_eq!(grammars.len(), 2);
    assert!(grammars[0].get("trainingCounts").is_none());
    assert_eq!(grammars[1]["trainingCounts"]["status"], json!("loaded"));
    assert_eq!(grammars[1]["trainingCounts"]["origin"], json!("pack"));
    assert_eq!(
        grammars[1]["trainingCounts"]["source"]["corpusName"],
        json!("Tam Corpus")
    );

    let cost_of = |reply: &Value, word: &str| -> f64 {
        reply["results"][0]["suggestions"]
            .as_array()
            .expect("suggestions")
            .iter()
            .find(|s| s["word"] == word)
            .expect("word suggested")["cost"]
            .as_f64()
            .unwrap()
    };

    // Initially pack-loaded TRNG favors `tal`.
    assert!(cost_of(&lines[1], "tal") < cost_of(&lines[1], "kal"));
    // Runtime override swaps to `kal`.
    assert_eq!(lines[2]["loaded"], json!(true));
    assert_eq!(lines[2]["changed"], json!(true));
    assert!(cost_of(&lines[3], "kal") < cost_of(&lines[3], "tal"));
    // Runtime clear removes training bias so `tal` and `kal` tie at equal edit cost.
    assert_eq!(lines[4]["loaded"], json!(false));
    assert_eq!(lines[4]["changed"], json!(true));
    assert_eq!(cost_of(&lines[5], "tal"), cost_of(&lines[5], "kal"));
}

#[test]
fn pack_word_counts_trng_v2_lifts_attested_candidates_only_when_weighted() {
    let dir = tempfile::tempdir().unwrap();
    let snap = dir.path().join("wc.snapshot.json");
    std::fs::write(&snap, training_snapshot("tpx", "go", true).to_json()).unwrap();

    // Neutral training counts (equal counts for `tal` and `kal`).
    let text = dir.path().join("neutral.txt");
    std::fs::write(&text, "tal kal\n").unwrap();
    let stats = dir.path().join("stats.json");
    run_morpheme_stats(&snap, &[text.as_path()], &stats);

    // Surface-word counts TSV favoring `tal` strongly over `kal`.
    let word_counts = dir.path().join("words.tsv");
    std::fs::write(&word_counts, "tal\t5000\nkal\t1\n").unwrap();

    // `--word-counts` without `--training-counts` is refused.
    let bad_pack = dir.path().join("bad.pgpack");
    let bad_status = Command::new(BIN)
        .args(["pack"])
        .arg(&snap)
        .args(["--out"])
        .arg(&bad_pack)
        .args(["--word-counts"])
        .arg(&word_counts)
        .args(["--no-screen"])
        .status()
        .unwrap();
    assert!(!bad_status.success());

    // Build pack with TRNG v2 word counts.
    let pack = dir.path().join("wc.pgpack");
    let status = Command::new(BIN)
        .args(["pack"])
        .arg(&snap)
        .args(["--out"])
        .arg(&pack)
        .args(["--training-counts"])
        .arg(&stats)
        .args(["--word-counts"])
        .arg(&word_counts)
        .args(["--no-screen"])
        .status()
        .unwrap();
    assert!(status.success());

    let raw = std::fs::read(&pack).unwrap();
    let read = pg_pack::read_pack_with_limits(&raw, pg_pack::PackLimits::untrusted_native())
        .expect("read TRNG v2 pack");
    let env: Value =
        serde_json::from_slice(read.training_payload.as_deref().expect("TRNG present")).unwrap();
    assert_eq!(env["schemaVersion"], 2);
    assert_eq!(env["wordCounts"], json!([["kal", 1], ["tal", 5000]]));

    // Serve and compare attested_word_weight = 0.0 vs 0.662 (with units_per_nat = 0.0).
    let default_toml = include_str!("../../pg-service/weights/default.toml");
    let w_off = default_toml
        .replace("units_per_nat = 0.033", "units_per_nat = 0.0")
        .replace("attested_word_weight = 0.662", "attested_word_weight = 0.0");
    let w_on = default_toml.replace("units_per_nat = 0.033", "units_per_nat = 0.0");

    let mut child = Command::new(BIN)
        .args(["serve", "--grammar"])
        .arg(&pack)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn serve");
    let mut stdin = child.stdin.take().unwrap();
    let requests = [
        json!({"id": "off", "op": "suggest", "word": "gal", "maxEdits": 1, "suggestWeights": w_off}),
        json!({"id": "on", "op": "suggest", "word": "gal", "maxEdits": 1, "suggestWeights": w_on}),
        json!({"id": "bye", "op": "shutdown"}),
    ];
    for req in &requests {
        writeln!(stdin, "{req}").unwrap();
    }
    drop(stdin);

    let reader = BufReader::new(child.stdout.take().unwrap());
    let lines: Vec<Value> = reader
        .lines()
        .map(|l| serde_json::from_str(&l.unwrap()).unwrap())
        .collect();
    assert!(child.wait().unwrap().success());

    let cost_of = |reply: &Value, word: &str| -> f64 {
        reply["results"][0]["suggestions"]
            .as_array()
            .expect("suggestions")
            .iter()
            .find(|s| s["word"] == word)
            .expect("word suggested")["cost"]
            .as_f64()
            .unwrap()
    };
    assert_eq!(lines[0]["trainingCounts"]["status"], json!("loaded"));
    assert_eq!(
        cost_of(&lines[1], "tal"),
        cost_of(&lines[1], "kal"),
        "attested_word_weight = 0.0 must change nothing"
    );
    assert!(
        cost_of(&lines[2], "tal") < cost_of(&lines[2], "kal"),
        "attested_word_weight = 0.662 must lift attested `tal` ahead of `kal`: {}",
        lines[2]
    );

    // Empty `--word-counts` file is refused.
    let empty_wc = dir.path().join("empty.tsv");
    std::fs::write(&empty_wc, "").unwrap();
    let empty_status = Command::new(BIN)
        .args(["pack"])
        .arg(&snap)
        .args(["--out"])
        .arg(&bad_pack)
        .args(["--training-counts"])
        .arg(&stats)
        .args(["--word-counts"])
        .arg(&empty_wc)
        .args(["--no-screen"])
        .status()
        .unwrap();
    assert!(!empty_status.success());

    // Attaching JSON `--word-counts` to an existing `.pgpack` writes valid TRNG v2.
    let base_pack = dir.path().join("base.pgpack");
    assert!(Command::new(BIN)
        .args(["pack"])
        .arg(&snap)
        .args(["--out"])
        .arg(&base_pack)
        .args(["--no-screen"])
        .status()
        .unwrap()
        .success());
    let json_wc = dir.path().join("words.json");
    std::fs::write(&json_wc, r#"[["kal", 900], ["tal", 2]]"#).unwrap();
    let attached_pack = dir.path().join("attached.pgpack");
    assert!(Command::new(BIN)
        .args(["pack"])
        .arg(&base_pack)
        .args(["--out"])
        .arg(&attached_pack)
        .args(["--training-counts"])
        .arg(&stats)
        .args(["--word-counts"])
        .arg(&json_wc)
        .status()
        .unwrap()
        .success());
    let attached_raw = std::fs::read(&attached_pack).unwrap();
    let attached_read =
        pg_pack::read_pack_with_limits(&attached_raw, pg_pack::PackLimits::untrusted_native())
            .expect("read attached TRNG v2 pack");
    let attached_env: Value = serde_json::from_slice(
        attached_read
            .training_payload
            .as_deref()
            .expect("TRNG present"),
    )
    .unwrap();
    assert_eq!(attached_env["schemaVersion"], 2);
    assert_eq!(
        attached_env["wordCounts"],
        json!([["kal", 900], ["tal", 2]])
    );
    assert!(attached_env["wordCountsSha256"].is_string());
}

fn minimal_pgmlm1_bytes(grammar_hash: [u8; 32], vocab_hash: [u8; 32]) -> Vec<u8> {
    let cfg = pg_morphlm::ModelConfig {
        d_model: 32,
        n_layers: 1,
        n_heads: 2,
        d_ff: 64,
        max_seq_len: 16,
        n_roots: 8,
        n_pos: 4,
        n_root_pos: 4,
        n_morph: 0,
        n_slot: 0,
        n_ord: 0,
        n_excl_logits: 2,
        n_rep: 2,
        qk_norm: true,
        attn_gate: false,
        diff_attn: false,
        tie_root_out: true,
        rope_base: 10000.0,
        norm_eps: 1e-6,
    };
    let mut model = pg_morphlm::MorphLm::synthetic(cfg, 7, pg_morphlm::Precision::I8);
    model.grammar_hash = grammar_hash;
    model.vocab_hash = vocab_hash;
    model.to_bytes(true).expect("serialize PGMLM1")
}

#[test]
fn attach_mlm_and_mlv_preserves_signature_and_fingerprint() {
    let dir = tempfile::tempdir().unwrap();
    let snap_path = dir.path().join("mlm.snapshot.json");
    std::fs::write(&snap_path, training_snapshot("sen", "go", true).to_json()).unwrap();

    let key_path = dir.path().join("ed25519.key");
    std::fs::write(&key_path, "0b".repeat(32)).unwrap();

    let base_pack = dir.path().join("base.pgpack");
    let status = Command::new(BIN)
        .args(["pack"])
        .arg(&snap_path)
        .args(["--out"])
        .arg(&base_pack)
        .args(["--sign-key"])
        .arg(&key_path)
        .args(["--key-id", "mlm-k1", "--no-screen"])
        .status()
        .unwrap();
    assert!(status.success());

    let limits = pg_pack::PackLimits::untrusted_native().with_require_valid_signature(true);
    let base_read = pg_pack::read_pack_with_limits(&std::fs::read(&base_pack).unwrap(), limits)
        .expect("read base pack");
    let bundle = pg_service::decode_pack_bundle(&base_read, &limits).expect("decode base bundle");
    let g_hash = pg_service::morphlm_grammar_hash(&bundle.source.semantic_hash);
    let v_hash = pg_service::morphlm_vocab_hash(&bundle.grammar).expect("vocab hash");

    let mlm_path = dir.path().join("valid.pgmlm1");
    let mlm_bytes = minimal_pgmlm1_bytes(g_hash, v_hash);
    std::fs::write(&mlm_path, &mlm_bytes).unwrap();

    let mlv_path = dir.path().join("vocab.mlv1.json");
    let mlv_json = serde_json::to_vec(&json!({
        "version": 1,
        "root_to_id": {"entry-kal:msa-kal": 6},
        "pos_to_id": {"v": 6},
        "morph_to_id": {},
        "slot_to_id": {}
    }))
    .unwrap();
    std::fs::write(&mlv_path, &mlv_json).unwrap();

    let out_pack = dir.path().join("with-mlm-mlv.pgpack");
    let attach_out = Command::new(BIN)
        .args(["pack"])
        .arg(&base_pack)
        .args(["--out"])
        .arg(&out_pack)
        .args(["--attach-mlm"])
        .arg(&mlm_path)
        .args(["--attach-mlv"])
        .arg(&mlv_path)
        .args(["--json"])
        .output()
        .unwrap();
    assert!(
        attach_out.status.success(),
        "attach mlm+mlv failed: stderr={}",
        String::from_utf8_lossy(&attach_out.stderr)
    );
    let summary: Value = serde_json::from_slice(&attach_out.stdout).unwrap();
    assert_eq!(summary["hasMorphLm"], json!(true));
    assert_eq!(summary["hasMorphLmVocab"], json!(true));
    assert_eq!(summary["sections"]["morphlmBytes"], json!(mlm_bytes.len()));
    assert_eq!(
        summary["sections"]["morphlmVocabBytes"],
        json!(mlv_json.len())
    );

    let out_read = pg_pack::read_pack_with_limits(&std::fs::read(&out_pack).unwrap(), limits)
        .expect("read attached pack");
    assert_eq!(out_read.signature_state, pg_pack::SignatureState::Valid);
    assert_eq!(
        out_read.manifest.package_fingerprint,
        base_read.manifest.package_fingerprint
    );
    assert_eq!(
        out_read.morphlm_payload.as_deref(),
        Some(mlm_bytes.as_slice())
    );
    assert_eq!(
        out_read.morphlm_vocab_payload.as_deref(),
        Some(mlv_json.as_slice())
    );

    // Fresh pack from snapshot with matching PGMLM1 also succeeds.
    let fresh_pack = dir.path().join("fresh-with-mlm.pgpack");
    let fresh_out = Command::new(BIN)
        .args(["pack"])
        .arg(&snap_path)
        .args(["--out"])
        .arg(&fresh_pack)
        .args(["--attach-mlm"])
        .arg(&mlm_path)
        .args(["--no-screen"])
        .output()
        .unwrap();
    assert!(
        fresh_out.status.success(),
        "fresh pack --attach-mlm failed: stderr={}",
        String::from_utf8_lossy(&fresh_out.stderr)
    );

    // Wrong grammar_hash must fail fast (exit 2) on both existing .pgpack and fresh pack.
    let wrong_g_hash = [0x99u8; 32];
    let bad_g_mlm = dir.path().join("bad-grammar.pgmlm1");
    std::fs::write(&bad_g_mlm, minimal_pgmlm1_bytes(wrong_g_hash, v_hash)).unwrap();
    for (input, label) in [(&base_pack, "repack"), (&snap_path, "fresh")] {
        let out = Command::new(BIN)
            .args(["pack"])
            .arg(input)
            .args(["--out"])
            .arg(dir.path().join(format!("bad-g-{label}.pgpack")))
            .args(["--attach-mlm"])
            .arg(&bad_g_mlm)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{label} exit code");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("grammar_hash mismatch"),
            "{label}: {stderr}"
        );
        assert!(
            stderr.contains(&"99".repeat(32)),
            "{label} missing actual hash: {stderr}"
        );
        assert!(
            stderr.contains(&bundle.source.semantic_hash),
            "{label} missing expected hash: {stderr}"
        );
        assert!(
            stderr.contains("semanticHash"),
            "{label} missing semanticHash hint: {stderr}"
        );
    }

    // Wrong vocab_hash must fail fast (exit 2).
    let wrong_v_hash = [0x88u8; 32];
    let bad_v_mlm = dir.path().join("bad-vocab.pgmlm1");
    std::fs::write(&bad_v_mlm, minimal_pgmlm1_bytes(g_hash, wrong_v_hash)).unwrap();
    let bad_v_out = Command::new(BIN)
        .args(["pack"])
        .arg(&base_pack)
        .args(["--out"])
        .arg(dir.path().join("bad-v.pgpack"))
        .args(["--attach-mlm"])
        .arg(&bad_v_mlm)
        .output()
        .unwrap();
    assert_eq!(bad_v_out.status.code(), Some(1));
    let bad_v_stderr = String::from_utf8_lossy(&bad_v_out.stderr);
    assert!(
        bad_v_stderr.contains("vocab_hash mismatch"),
        "{bad_v_stderr}"
    );
    assert!(bad_v_stderr.contains(&"88".repeat(32)), "{bad_v_stderr}");

    // Corrupt / non-PGMLM1 bytes must fail fast (exit 2).
    let corrupt_mlm = dir.path().join("corrupt.pgmlm1");
    std::fs::write(&corrupt_mlm, b"PGMLM1-test-placeholder-bytes").unwrap();
    let corrupt_out = Command::new(BIN)
        .args(["pack"])
        .arg(&base_pack)
        .args(["--out"])
        .arg(dir.path().join("corrupt.pgpack"))
        .args(["--attach-mlm"])
        .arg(&corrupt_mlm)
        .output()
        .unwrap();
    assert_eq!(corrupt_out.status.code(), Some(1));
    assert_eq!(out_read.signature_state, pg_pack::SignatureState::Valid);
    assert_eq!(
        out_read.manifest.package_fingerprint,
        base_read.manifest.package_fingerprint
    );
    assert_eq!(
        out_read.morphlm_payload.as_deref(),
        Some(mlm_bytes.as_slice())
    );
    assert_eq!(
        out_read.morphlm_vocab_payload.as_deref(),
        Some(mlv_json.as_slice())
    );

    // Invalid MLV1 version must be refused before writing.
    let bad_mlv = dir.path().join("bad-mlv.json");
    std::fs::write(&bad_mlv, r#"{"version": 2}"#).unwrap();
    let bad_status = Command::new(BIN)
        .args(["pack"])
        .arg(&base_pack)
        .args(["--out"])
        .arg(dir.path().join("bad.pgpack"))
        .args(["--attach-mlv"])
        .arg(&bad_mlv)
        .status()
        .unwrap();
    assert!(!bad_status.success());

    // Malformed MLV1 map value type must also be refused before writing.
    let bad_type_mlv = dir.path().join("bad-type-mlv.json");
    std::fs::write(
        &bad_type_mlv,
        r#"{"version": 1, "root_to_id": {"x": "not-int"}}"#,
    )
    .unwrap();
    let bad_type_status = Command::new(BIN)
        .args(["pack"])
        .arg(&base_pack)
        .args(["--out"])
        .arg(dir.path().join("bad-type.pgpack"))
        .args(["--attach-mlv"])
        .arg(&bad_type_mlv)
        .status()
        .unwrap();
    assert!(!bad_type_status.success());
}

#[test]
fn pack_attach_and_strip_weights_preserve_signature_and_sections() {
    let dir = tempfile::tempdir().expect("tempdir");
    let snap_path = dir.path().join("grammar.json");
    std::fs::write(&snap_path, training_snapshot("sen", "go", false).to_json()).unwrap();

    let key_path = dir.path().join("ed25519.key");
    std::fs::write(&key_path, "07".repeat(32)).unwrap();

    let base_pack = dir.path().join("base.pgpack");
    let status = Command::new(BIN)
        .args(["pack"])
        .arg(&snap_path)
        .args(["--out"])
        .arg(&base_pack)
        .args(["--sign-key"])
        .arg(&key_path)
        .args(["--key-id", "pub-k1", "--no-screen"])
        .status()
        .unwrap();
    assert!(status.success());

    let limits = pg_pack::PackLimits::untrusted_native();
    let base_read = pg_pack::read_pack_with_limits(&std::fs::read(&base_pack).unwrap(), limits)
        .expect("read base pack");
    let bundle = pg_service::decode_pack_bundle(&base_read, &limits).expect("decode base bundle");
    let g_hash = pg_service::morphlm_grammar_hash(&bundle.source.semantic_hash);
    let v_hash = pg_service::morphlm_vocab_hash(&bundle.grammar).expect("vocab hash");

    let mlm_path = dir.path().join("valid.pgmlm1");
    let mlm_bytes = minimal_pgmlm1_bytes(g_hash, v_hash);
    std::fs::write(&mlm_path, &mlm_bytes).unwrap();
    let mlv_path = dir.path().join("vocab.mlv1.json");
    let mlv_bytes = serde_json::to_vec(&json!({
        "version": 1,
        "root_to_id": {"entry-kal:msa-kal": 6},
        "pos_to_id": {"v": 6},
        "morph_to_id": {},
        "slot_to_id": {}
    }))
    .unwrap();
    std::fs::write(&mlv_path, &mlv_bytes).unwrap();

    let weights_toml = "\
format = \"pangloss-suggest-weights/v1\"\n\
language = \"sen\"\n\
[edit]\nsub = 1.0\nins = 1.0\ndel = 1.0\ntrans = 1.0\n\
[variant]\ncase = 0.0\ndiacritic = 0.0\nscript = 0.0\n\
[tier]\nedit1_offset = 0.0\nedit2_offset = 101.0\n\
[wordlist]\nvouched_cost_scale = 0.8\n\
[frequency]\nunits_per_nat = 0.5\ndocument_weight = 0.0\nattested_word_weight = 1.2\ndoc_word_weight = 0.3\n\
[keyboard]\nscale = 1.0\n";
    let weights_path = dir.path().join("weights.toml");
    std::fs::write(&weights_path, weights_toml).unwrap();

    // Invalid flag combos fail with exit 2.
    let both_out = Command::new(BIN)
        .args(["pack"])
        .arg(&base_pack)
        .args(["--out"])
        .arg(dir.path().join("both.pgpack"))
        .args(["--attach-weights"])
        .arg(&weights_path)
        .args(["--strip-weights"])
        .output()
        .unwrap();
    assert_eq!(both_out.status.code(), Some(2));

    let strip_fresh = Command::new(BIN)
        .args(["pack"])
        .arg(&snap_path)
        .args(["--out"])
        .arg(dir.path().join("strip-fresh.pgpack"))
        .args(["--strip-weights", "--no-screen"])
        .output()
        .unwrap();
    assert_eq!(strip_fresh.status.code(), Some(2));

    // Attach MLM1 + MLV1 + SWGT onto signed pack; signature and all sections must survive.
    let with_all = dir.path().join("with-all.pgpack");
    let attach_out = Command::new(BIN)
        .args(["pack"])
        .arg(&base_pack)
        .args(["--out"])
        .arg(&with_all)
        .args(["--attach-mlm"])
        .arg(&mlm_path)
        .args(["--attach-mlv"])
        .arg(&mlv_path)
        .args(["--attach-weights"])
        .arg(&weights_path)
        .args(["--json"])
        .output()
        .unwrap();
    assert!(
        attach_out.status.success(),
        "attach weights failed: stderr={}",
        String::from_utf8_lossy(&attach_out.stderr)
    );
    let summary: Value = serde_json::from_slice(&attach_out.stdout).unwrap();
    assert_eq!(summary["hasSpellerWeights"], json!(true));
    assert_eq!(
        summary["sections"]["spellerWeightsBytes"],
        json!(weights_toml.len())
    );

    let with_all_read = pg_pack::read_pack_with_limits(&std::fs::read(&with_all).unwrap(), limits)
        .expect("read attached pack");
    assert_eq!(
        with_all_read.signature_state,
        pg_pack::SignatureState::Valid
    );
    assert_eq!(
        with_all_read.manifest.package_fingerprint,
        base_read.manifest.package_fingerprint
    );
    assert_eq!(
        with_all_read.morphlm_payload.as_deref(),
        Some(mlm_bytes.as_slice())
    );
    assert_eq!(
        with_all_read.morphlm_vocab_payload.as_deref(),
        Some(mlv_bytes.as_slice())
    );
    assert_eq!(
        with_all_read.speller_weights_payload.as_deref(),
        Some(weights_toml.as_bytes())
    );

    let session =
        pg_service::Session::open_pack(&with_all_read, &limits, pg_parse::EngineConfig::cli())
            .expect("open pack with SWGT");
    let expected = pg_service::suggest_weights::SuggestWeights::from_text(weights_toml).unwrap();
    assert_eq!(session.speller_weights().unwrap().as_ref(), &expected);

    // Invalid TOML must fail without writing output pack.
    let bad_toml = dir.path().join("bad.toml");
    std::fs::write(
        &bad_toml,
        "format = \"pangloss-suggest-weights/v1\"\nunknown_key = 1\n",
    )
    .unwrap();
    let bad_out = dir.path().join("bad-swgt.pgpack");
    let bad_status = Command::new(BIN)
        .args(["pack"])
        .arg(&base_pack)
        .args(["--out"])
        .arg(&bad_out)
        .args(["--attach-weights"])
        .arg(&bad_toml)
        .output()
        .unwrap();
    assert!(!bad_status.status.success());
    assert!(!bad_out.exists(), "invalid TOML must not write output pack");

    // Strip SWGT while preserving signature + MLM1 + MLV1.
    let stripped = dir.path().join("stripped.pgpack");
    let strip_out = Command::new(BIN)
        .args(["pack"])
        .arg(&with_all)
        .args(["--out"])
        .arg(&stripped)
        .args(["--strip-weights", "--json"])
        .output()
        .unwrap();
    assert!(
        strip_out.status.success(),
        "strip weights failed: stderr={}",
        String::from_utf8_lossy(&strip_out.stderr)
    );
    let strip_summary: Value = serde_json::from_slice(&strip_out.stdout).unwrap();
    assert!(strip_summary.get("hasSpellerWeights").is_none());

    let stripped_read = pg_pack::read_pack_with_limits(&std::fs::read(&stripped).unwrap(), limits)
        .expect("read stripped pack");
    assert_eq!(
        stripped_read.signature_state,
        pg_pack::SignatureState::Valid
    );
    assert_eq!(
        stripped_read.manifest.package_fingerprint,
        base_read.manifest.package_fingerprint
    );
    assert!(stripped_read.speller_weights_payload.is_none());
    assert_eq!(
        stripped_read.morphlm_payload.as_deref(),
        Some(mlm_bytes.as_slice())
    );
    assert_eq!(
        stripped_read.morphlm_vocab_payload.as_deref(),
        Some(mlv_bytes.as_slice())
    );

    let stripped_session =
        pg_service::Session::open_pack(&stripped_read, &limits, pg_parse::EngineConfig::cli())
            .expect("open stripped pack");
    assert!(stripped_session.speller_weights().is_none());

    // Fresh pack build with --attach-weights embeds SWGT directly.
    let fresh_pack = dir.path().join("fresh-swgt.pgpack");
    let fresh_out = Command::new(BIN)
        .args(["pack"])
        .arg(&snap_path)
        .args(["--out"])
        .arg(&fresh_pack)
        .args(["--attach-weights"])
        .arg(&weights_path)
        .args(["--no-screen", "--json"])
        .output()
        .unwrap();
    assert!(
        fresh_out.status.success(),
        "fresh pack --attach-weights failed: stderr={}",
        String::from_utf8_lossy(&fresh_out.stderr)
    );
    let fresh_summary: Value = serde_json::from_slice(&fresh_out.stdout).unwrap();
    assert_eq!(fresh_summary["hasSpellerWeights"], json!(true));
    let fresh_read = pg_pack::read_pack_with_limits(&std::fs::read(&fresh_pack).unwrap(), limits)
        .expect("read fresh pack");
    assert_eq!(
        fresh_read.speller_weights_payload.as_deref(),
        Some(weights_toml.as_bytes())
    );
}
