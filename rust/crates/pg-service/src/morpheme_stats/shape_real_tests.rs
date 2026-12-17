//! Local check on exported real counts: `PG_SHAPE_REAL_DIR` holds `<lang>.json` from `real_export.py`; a run without it checks nothing.

use std::time::Instant;

use serde::Deserialize;

use super::document::{KeyIds, MorphemeStats, Totals};
use super::shape::{Shape, ShapeCounts, ShapeLexicon, ShapeReading, ShapeRoot};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Export {
    class_size: Vec<u32>,
    root_class: Vec<u32>,
    affix_slot: Vec<u32>,
    class_rows: Vec<(u32, Vec<u32>, u64)>,
    root_rows: Vec<(u32, Vec<u32>, u64)>,
    root_totals: Vec<(u32, u64)>,
    compound: u64,
    single: u64,
    queries: Vec<Query>,
}

#[derive(Deserialize)]
struct Query {
    readings: Vec<Reading>,
    surprise: f64,
}

#[derive(Deserialize)]
struct Reading {
    roots: Vec<u32>,
    affixes: Vec<u32>,
    prob: f64,
}

fn counts_of(e: &Export) -> ShapeCounts {
    let mut counts = ShapeCounts::new();
    for (c, s, n) in &e.class_rows {
        counts.set_class_row(*c, s, *n);
    }
    for (r, s, n) in &e.root_rows {
        counts.set_root_row(*r, s, *n);
    }
    for &(r, n) in &e.root_totals {
        counts.set_root_total(r, n);
    }
    counts.set_readings(e.compound, e.single);
    counts
}

#[test]
fn real_counts_load_and_score_like_the_python_reference() {
    let Ok(dir) = std::env::var("PG_SHAPE_REAL_DIR") else {
        return;
    };
    let mut report = String::new();
    for lang in ["tam", "sme", "swh"] {
        let e: Export =
            serde_json::from_slice(&std::fs::read(format!("{dir}/{lang}.json")).unwrap()).unwrap();
        let counts = counts_of(&e);
        let classes: Vec<String> = (0..e.class_size.len())
            .map(|i| format!("c{i:05}"))
            .collect();
        let affixes: Vec<String> = (0..e.affix_slot.len())
            .map(|i| format!("a{i:035}"))
            .collect();
        let roots: Vec<String> = (0..e.root_class.len())
            .map(|i| format!("r{i:035}"))
            .collect();
        let doc = MorphemeStats::from_counts(
            "sha256:x".into(),
            1,
            Totals::default(),
            &counts,
            (&classes, &affixes, &roots),
        );
        let bytes = serde_json::to_vec(&doc).unwrap();
        std::fs::write(format!("{dir}/{lang}.doc.json"), &bytes).unwrap();
        let started = Instant::now();
        let parsed: MorphemeStats = serde_json::from_slice(&bytes).unwrap();
        let ids = KeyIds::of(&classes, &affixes, &roots);
        let back = parsed.to_counts(&ids).unwrap();
        let lexicon = ShapeLexicon::new(
            e.class_size.clone(),
            e.root_class.clone(),
            e.affix_slot.clone(),
        )
        .unwrap();
        let shape = Shape::new(&back, lexicon).unwrap();
        let load = started.elapsed();
        let mut worst: f64 = 0.0;
        let mut worst_word: f64 = 0.0;
        let mut readings = 0;
        for q in &e.queries {
            let roots: Vec<Vec<ShapeRoot>> = q
                .readings
                .iter()
                .map(|r| r.roots.iter().map(|&x| ShapeRoot::Lexical(x)).collect())
                .collect();
            let rs: Vec<ShapeReading> = q
                .readings
                .iter()
                .zip(&roots)
                .map(|(r, roots)| ShapeReading {
                    roots,
                    affixes: &r.affixes,
                })
                .collect();
            for (r, rd) in q.readings.iter().zip(&rs) {
                worst = worst.max((shape.reading_probability(*rd, &[]).ln() - r.prob).abs());
                readings += 1;
            }
            let got = shape.word_surprise(rs.iter().copied(), &[]).unwrap();
            worst_word = worst_word.max((got - q.surprise).abs());
        }
        report += &format!(
            "{lang}: readings {readings}, max |dln| reading {worst:.3e}, word {worst_word:.3e}, heap {} B, load {:?}, document {} B\n",
            shape.heap_bytes(),
            load,
            bytes.len()
        );
        assert!(worst < 1e-9 && worst_word < 1e-9, "{report}");
    }
    std::fs::write(format!("{dir}/report.txt"), report).unwrap();
}

#[test]
fn real_grammars_report_their_roots_no_class_describes() {
    let Ok(dir) = std::env::var("PG_SHAPE_SNAP_DIR") else {
        return;
    };
    let mut report = String::new();
    for lang in ["tam", "sme", "swh"] {
        let path = std::path::PathBuf::from(format!("{dir}/{lang}/{lang}.snap.json"));
        let loaded = pg_load::load(
            pg_load::Source::Path(&path),
            &pg_load::LoadOptions::default(),
        )
        .unwrap();
        let snapshot = loaded
            .snapshot
            .expect("a snapshot load returns its snapshot");
        let metadata = crate::rich_trace::metadata_from_snapshot(snapshot, "snapshot");
        let source = crate::session::GrammarSource {
            semantic_hash: metadata.grammar_hash.clone().expect("a snapshot hashes"),
            writing_system_digest: metadata.writing_system_digest.clone(),
        };
        let session = crate::Session::open(
            loaded.grammar,
            source,
            pg_parse::EngineConfig::cli(),
            crate::session::LoadReport {
                metadata,
                ..Default::default()
            },
        );
        let inventory = super::inventory::Inventory::of(session.grammar()).unwrap();
        let ids = &inventory.shape;
        let none = ids
            .classes
            .iter()
            .position(|k| k == super::inventory::NO_CLASS_KEY);
        let classless = none.map_or(0, |c| ids.lexicon.class_size(c as u32));
        let named = ids.classes.len() - usize::from(none.is_some());
        report += &format!(
            "{lang}: roots {}, stem classes {named}, roots in no class {classless}\n",
            ids.roots.len()
        );
    }
    std::fs::write(format!("{dir}/classless-report.txt"), report).unwrap();
}
