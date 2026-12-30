//! `pangloss translate-diff`: deterministic text and JSON change reports over edited packs and snapshots.

use std::path::Path;
use std::process::Command;

use serde_json::Value;

fn replace_gloss(snapshot: &mut pg_snapshot::Snapshot, old: &str, new: &str) {
    let mut replaced = 0;
    for entry in &mut snapshot.lexicon.entries {
        for sense in &mut entry.senses {
            for gloss in &mut sense.gloss {
                if gloss.form == old {
                    gloss.form = new.to_string();
                    replaced += 1;
                }
            }
        }
    }
    assert!(replaced > 0, "expected gloss {old:?}");
}

fn remove_entry_by_gloss(snapshot: &mut pg_snapshot::Snapshot, target_gloss: &str) {
    let before = snapshot.lexicon.entries.len();
    snapshot.lexicon.entries.retain(|e| {
        !e.senses
            .iter()
            .any(|s| s.gloss.iter().any(|g| g.form == target_gloss))
    });
    assert!(snapshot.lexicon.entries.len() < before);
}

#[test]
fn translate_diff_compares_packed_grammars_deterministically() {
    let project = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/word-translation.fwdata");
    let base_snap = pg_fwdata::import_file(&project)
        .expect("example project imports")
        .0;

    let mut before_snap = base_snap.clone();
    remove_entry_by_gloss(&mut before_snap, "sing");
    let mut after_snap = base_snap;
    remove_entry_by_gloss(&mut after_snap, "go");
    replace_gloss(&mut after_snap, "plank", "timber");

    let dir = tempfile::tempdir().expect("tempdir");
    let before_json = dir.path().join("before.json");
    let after_json = dir.path().join("after.json");
    std::fs::write(&before_json, before_snap.to_json()).expect("write before");
    std::fs::write(&after_json, after_snap.to_json()).expect("write after");

    let before_pack = dir.path().join("before.pgpack");
    let after_pack = dir.path().join("after.pgpack");
    for (src, dst) in [(&before_json, &before_pack), (&after_json, &after_pack)] {
        let packed = Command::new(env!("CARGO_BIN_EXE_pangloss"))
            .arg("pack")
            .arg(src)
            .arg("--out")
            .arg(dst)
            .output()
            .expect("pack runs");
        assert!(
            packed.status.success(),
            "pack failed: {}",
            String::from_utf8_lossy(&packed.stderr)
        );
    }

    let words_path = dir.path().join("words.txt");
    std::fs::write(&words_path, "zedwezim\ntavrik\nklybeq\nwemim\nzevropabem\n")
        .expect("write words");

    let run = |extra: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_pangloss"))
            .arg("translate-diff")
            .arg(&before_pack)
            .arg(&after_pack)
            .arg(&words_path)
            .args(extra)
            .output()
            .expect("translate-diff runs");
        assert!(
            out.status.success(),
            "translate-diff failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).expect("UTF-8")
    };

    let text_a = run(&[]);
    let text_b = run(&[]);
    assert_eq!(text_a, text_b, "text output must be byte-identical");
    assert_eq!(
        text_a,
        concat!(
            "total=5\tunchanged=2\tchanged=1\tgained=1\tlost=1\n",
            "changed\tklybeq\tplank | bench\ttimber | bench\n",
            "lost\twemim\tI went\t-\n",
            "gained\tzedwezim\t-\tI sang\n",
        )
    );

    let json_a = run(&["--json"]);
    let out_file = dir.path().join("diff.json");
    let file_stdout = run(&["--json", "--out", out_file.to_str().expect("utf8 path")]);
    assert!(file_stdout.is_empty());
    let json_b = std::fs::read_to_string(&out_file).expect("read out file");
    assert_eq!(json_a, json_b, "JSON output must be byte-identical");

    let doc: Value = serde_json::from_str(&json_a).expect("valid JSON");
    assert_eq!(doc["schema"], "pangloss.translate-diff");
    assert_eq!(doc["schemaVersion"], 1);
    assert_eq!(doc["summary"]["total"], 5);
    assert_eq!(doc["summary"]["unchanged"], 2);
    assert_eq!(doc["summary"]["changed"], 1);
    assert_eq!(doc["summary"]["gained"], 1);
    assert_eq!(doc["summary"]["lost"], 1);
    let changes = doc["changes"].as_array().expect("changes array");
    assert_eq!(changes.len(), 3);
    let words: Vec<&str> = changes
        .iter()
        .map(|c| c["word"].as_str().expect("word"))
        .collect();
    assert_eq!(words, ["klybeq", "wemim", "zedwezim"]);
    assert_ne!(
        doc["beforeTranslationRevision"],
        doc["afterTranslationRevision"]
    );
}
