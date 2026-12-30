//! Integration tests for deterministic translation change reports across edited lexicons.

use std::path::Path;
use std::sync::Arc;

use pg_grammar::compile::test_support::compile_grammar;
use pg_parse::EngineConfig;
use pg_service::translation_diff::{diff_grammars, format_text_report, DiffOptions};
use pg_snapshot::Snapshot;
use pg_translate::{ChangeKind, DiffSummary};

fn example_snapshot() -> Snapshot {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/word-translation.fwdata");
    pg_fwdata::import_file(&path)
        .expect("the example project imports")
        .0
}

fn compile(snapshot: &Snapshot) -> Arc<pg_grammar::model::Grammar> {
    Arc::new(
        compile_grammar(snapshot)
            .expect("the example project compiles")
            .0,
    )
}

fn replace_gloss(snapshot: &mut Snapshot, old: &str, new: &str) {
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
    assert!(replaced > 0, "expected at least one gloss {old:?}");
}

fn remove_entry_by_gloss(snapshot: &mut Snapshot, target_gloss: &str) {
    let before = snapshot.lexicon.entries.len();
    snapshot.lexicon.entries.retain(|e| {
        !e.senses
            .iter()
            .any(|s| s.gloss.iter().any(|g| g.form == target_gloss))
    });
    assert!(
        snapshot.lexicon.entries.len() < before,
        "expected an entry with gloss {target_gloss:?}"
    );
}

#[test]
fn reports_changed_gained_and_lost_words_omitting_unchanged_deterministically() {
    let base_snap = example_snapshot();
    // Before lacks "sing" (so zedwezim is gained in after); after lacks "go" (so wemim is lost) and edits "plank" -> "timber" (klybeq changed).
    let mut before_snap = base_snap.clone();
    remove_entry_by_gloss(&mut before_snap, "sing");
    let mut after_snap = base_snap.clone();
    remove_entry_by_gloss(&mut after_snap, "go");
    replace_gloss(&mut after_snap, "plank", "timber");
    let before_grammar = compile(&before_snap);
    let after_grammar = compile(&after_snap);

    let words = vec![
        "zedwezim".to_string(),
        "tavrik".to_string(),
        "klybeq".to_string(),
        "wemim".to_string(),
        "zevropabem".to_string(),
    ];
    let report = diff_grammars(
        &before_grammar,
        &after_grammar,
        &words,
        EngineConfig::cli(),
        DiffOptions::default(),
    );
    assert_eq!(report.schema, pg_service::translation_diff::SCHEMA);
    assert_eq!(
        report.schema_version,
        pg_service::translation_diff::SCHEMA_VERSION
    );
    assert_ne!(
        report.before_translation_revision, report.after_translation_revision,
        "editing a gloss must advance translationRevision"
    );
    assert_eq!(
        report.summary,
        DiffSummary {
            total: 5,
            unchanged: 2,
            changed: 1,
            gained: 1,
            lost: 1,
        }
    );
    let keys: Vec<(&str, ChangeKind)> = report
        .changes
        .iter()
        .map(|c| (c.word.as_str(), c.kind))
        .collect();
    assert_eq!(
        keys,
        vec![
            ("klybeq", ChangeKind::Changed),
            ("wemim", ChangeKind::Lost),
            ("zedwezim", ChangeKind::Gained),
        ]
    );
    let klybeq = &report.changes[0];
    let before_texts: Vec<&str> = klybeq
        .before
        .readings
        .iter()
        .map(|r| r.text.as_str())
        .collect();
    let after_texts: Vec<&str> = klybeq
        .after
        .readings
        .iter()
        .map(|r| r.text.as_str())
        .collect();
    assert_eq!(before_texts, ["plank", "bench"]);
    assert_eq!(after_texts, ["timber", "bench"]);

    // Byte-identical across repeated runs and shuffled word order.
    let shuffled = vec![
        "zevropabem".to_string(),
        "wemim".to_string(),
        "klybeq".to_string(),
        "tavrik".to_string(),
        "zedwezim".to_string(),
    ];
    let repeat = diff_grammars(
        &before_grammar,
        &after_grammar,
        &shuffled,
        EngineConfig::cli(),
        DiffOptions::default(),
    );
    assert_eq!(
        serde_json::to_string(&report).expect("json"),
        serde_json::to_string(&repeat).expect("json")
    );
    assert_eq!(format_text_report(&report), format_text_report(&repeat));
    assert_eq!(
        format_text_report(&report),
        concat!(
            "total=5\tunchanged=2\tchanged=1\tgained=1\tlost=1\n",
            "changed\tklybeq\tplank | bench\ttimber | bench\n",
            "lost\twemim\tI went\t-\n",
            "gained\tzedwezim\t-\tI sang\n",
        )
    );
}
