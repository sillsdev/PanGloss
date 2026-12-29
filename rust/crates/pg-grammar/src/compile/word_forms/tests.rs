use std::path::Path;

use pg_snapshot::{Snapshot, WsForm};

use super::*;
use crate::catalog::CatalogLexicon;
use crate::compile::{compile_project, CompileOptions};

/// The invented example project.
fn example() -> Snapshot {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/word-translation.fwdata");
    pg_fwdata::import_file(&path)
        .expect("the example project imports")
        .0
}

fn gloss(ws: &str, form: &str) -> WsForm {
    WsForm {
        ws: ws.to_string(),
        form: form.to_string(),
    }
}

/// Replaces the English gloss of the example's senses, `from` by `to`.
fn reglossed(changes: &[(&str, &str)]) -> Snapshot {
    let mut snapshot = example();
    for (from, to) in changes {
        let mut senses = snapshot
            .lexicon
            .entries
            .iter_mut()
            .flat_map(|e| &mut e.senses);
        let sense = senses
            .find(|s| s.gloss.iter().any(|g| g.ws == "en" && g.form == *from))
            .unwrap_or_else(|| panic!("no sense {from}"));
        sense.gloss = vec![gloss("en", to)];
    }
    snapshot
}

fn catalog(snapshot: &Snapshot) -> CatalogLexicon {
    let output = compile_project(snapshot, &CompileOptions::default()).expect("compiles");
    output
        .grammar
        .lexicon_catalog
        .expect("a project has a catalog")
}

fn rows_of(table: &CatalogWordForms, word: &str) -> Vec<(String, String)> {
    let rows = table.rows.iter().filter(|row| row[1] == word);
    rows.map(|row| (row[2].clone(), row[3].clone())).collect()
}

fn pairs(rows: &[(&str, &str)]) -> Vec<(String, String)> {
    let owned = rows.iter().map(|(a, b)| (a.to_string(), b.to_string()));
    owned.collect()
}

#[test]
fn a_catalog_keeps_the_forms_its_glosses_need_with_their_source() {
    let snapshot = reglossed(&[
        ("sing", "to Sing, chant"),
        ("go", "(to) go"),
        ("hit", "run away"),
        ("wood", "piece of wood"),
    ]);
    let table = catalog(&snapshot)
        .word_forms
        .expect("some glosses are irregular");
    assert_eq!(
        table.version,
        "en-wikidata-2026-12-23-rules1+en-corrections-2026.12.28-3"
    );
    assert_eq!(table.source, "wikidata-lexemes dump-2026-12-23");
    assert_eq!(table.licence, "CC0-1.0");
    assert_eq!(
        rows_of(&table, "sing"),
        pairs(&[("past", "sang"), ("pp", "sung")])
    );
    assert_eq!(
        rows_of(&table, "go"),
        pairs(&[("past", "went"), ("pl", "goes"), ("pp", "gone")])
    );
    assert!(rows_of(&table, "run").contains(&("past".into(), "ran".into())));
    assert!(rows_of(&table, "wood").is_empty());
    // A complex-form entry of the example is glossed "fight".
    assert!(rows_of(&table, "fight").contains(&("past".into(), "fought".into())));
    assert!(table
        .rows
        .iter()
        .all(|row| row.len() == 4 && row[0] == "en"));
    let words: BTreeSet<&str> = table.rows.iter().map(|row| row[1].as_str()).collect();
    assert!(
        words
            .iter()
            .all(|w| ["fight", "go", "run", "sing"].contains(w)),
        "{words:?}"
    );
}

#[test]
fn a_phrase_in_the_table_is_kept_whole_beside_its_head_word() {
    let table = catalog(&reglossed(&[("sing", "to lie down")]))
        .word_forms
        .expect("the phrase is listed");
    assert!(rows_of(&table, "lie down").contains(&("past".into(), "lay down".into())));
    assert!(rows_of(&table, "lie").is_empty());
}

#[test]
fn only_english_glosses_are_looked_up_and_no_forms_leave_no_table() {
    let mut snapshot = example();
    for sense in snapshot
        .lexicon
        .entries
        .iter_mut()
        .flat_map(|e| &mut e.senses)
    {
        sense.gloss = vec![gloss("fr", "go"), gloss("en", "plank")];
    }
    let lexicon = catalog(&snapshot);
    assert_eq!(lexicon.word_forms, None);
    let written = serde_json::to_string(&lexicon).expect("serializes");
    assert!(!written.contains("wordForms"));
    let read: CatalogLexicon =
        serde_json::from_str(&written).expect("a pack without the field loads");
    assert_eq!(read, lexicon);

    let regional = reglossed(&[("sing", "plank")]);
    let mut regional_only = regional;
    let mut senses = regional_only
        .lexicon
        .entries
        .iter_mut()
        .flat_map(|e| &mut e.senses);
    let sense = senses.next().expect("a sense");
    sense.gloss = vec![gloss("EN-gb", "swim")];
    let table = catalog(&regional_only)
        .word_forms
        .expect("an English variant counts");
    assert!(!rows_of(&table, "swim").is_empty());
}
