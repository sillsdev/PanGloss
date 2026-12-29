//! The invented example project, from its FieldWorks file to readings.

use std::collections::BTreeMap;
use std::path::Path;

use pg_grammar::compile::test_support::compile_grammar;
use pg_grammar_model::catalog::{label_for_morph_type, CatalogLexicon, CatalogMsaKind};
use pg_translate::{
    translate, word_forms, Kind, LeftOut, LeftOutReason, Lexicon, Piece, Position, Reading, Source,
    Unavailable,
};

struct Example {
    catalog: CatalogLexicon,
    lexicon: Lexicon,
}

impl Example {
    fn load() -> Self {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../pg-fwdata/tests/data/word-translation.fwdata");
        let (snapshot, _) = pg_fwdata::import_file(&path).expect("the example project imports");
        let (grammar, _) = compile_grammar(&snapshot).expect("the example project compiles");
        let catalog = grammar.lexicon_catalog.expect("a project has a catalog");
        let lexicon = Lexicon::from_catalog(Some(&catalog), &grammar.representative_msas)
            .expect("the catalog kept links");
        Self { catalog, lexicon }
    }

    /// The pieces of a word given as lexeme forms in written order; `ol.1` is the second `ol`.
    fn word(&self, forms: &str) -> Vec<Piece> {
        forms
            .split(' ')
            .enumerate()
            .map(|(place, form)| {
                let (form, nth) = form.split_once('.').unwrap_or((form, "0"));
                let (id, entry) = self
                    .catalog
                    .entries
                    .iter()
                    .filter(|(_, e)| e.lexeme_form.values().any(|v| v == form))
                    .nth(nth.parse().expect("a number"))
                    .unwrap_or_else(|| panic!("no entry {form}"));
                let msa = &entry.msas[0];
                Piece {
                    entry: id.clone(),
                    msa: msa.id.clone(),
                    infl_type: None,
                    kind: match msa.kind {
                        CatalogMsaKind::Stem => Kind::Stem,
                        CatalogMsaKind::Inflectional => Kind::Inflectional,
                        CatalogMsaKind::Derivational | CatalogMsaKind::Affix => Kind::Derivational,
                    },
                    position: match label_for_morph_type(entry.morph_type) {
                        "prefix" | "prefixing interfix" => Some(Position::Prefix),
                        "suffix" | "suffixing interfix" => Some(Position::Suffix),
                        _ => None,
                    },
                    place,
                    gloss: None,
                    root: None,
                }
            })
            .collect()
    }

    fn read(&self, analyses: &[&str]) -> Vec<Reading> {
        let analyses: Vec<Vec<Piece>> = analyses.iter().map(|a| self.word(a)).collect();
        translate(&self.lexicon, &analyses).readings
    }
}

fn texts(readings: &[Reading]) -> Vec<&str> {
    readings.iter().map(|r| r.text.as_str()).collect()
}

#[test]
fn a_linked_entry_shows_its_senses_in_order() {
    let example = Example::load();
    let singular = example.read(&["klyb eq"]);
    assert_eq!(texts(&singular), ["plank", "bench"]);
    assert!(singular
        .iter()
        .all(|r| r.source == Source::Entry && r.uncertain.is_empty() && r.not_said.is_empty()));
    let plural = example.read(&["klyb oy"]);
    assert_eq!(texts(&plural), ["planks"]);
    assert!(plural[0].uncertain.is_empty());
}

#[test]
fn inflection_goes_around_the_entry_that_replaces_stem_and_affix() {
    let readings = Example::load().read(&["ze vrop ab em"]);
    assert_eq!(texts(&readings), ["we fought"]);
    assert_eq!(readings[0].source, Source::Composed);
    assert!(readings[0].uncertain.is_empty() && readings[0].not_said.is_empty());
}

#[test]
fn two_classes_with_one_english_text_are_one_row() {
    let readings = Example::load().read(&["ze dwez ol", "ze dwez ol.1"]);
    assert_eq!(texts(&readings), ["they sang"]);
    assert_eq!(readings[0].analyses, [0, 1]);
}

#[test]
fn a_literal_reading_is_left_out_beside_one_that_says_every_piece() {
    let example = Example::load();
    let analyses: Vec<Vec<Piece>> = ["ze dwez im", "ze dwez im ix"]
        .iter()
        .map(|a| example.word(a))
        .collect();
    let translation = translate(&example.lexicon, &analyses);
    assert_eq!(texts(&translation.readings), ["I sang"]);
    assert_eq!(
        translation.left_out,
        [LeftOut {
            analysis: 1,
            why: LeftOutReason::Literal
        }]
    );
    let caus_and_literal = example.read(&["ze dwez ok im", "ze dwez im ix"]);
    assert_eq!(texts(&caus_and_literal), ["I caused to sing"]);
}

#[test]
fn a_catalog_without_links_is_unavailable() {
    let none = BTreeMap::new();
    let without = |catalog| Lexicon::from_catalog(catalog, &none).map(|_| ());
    assert_eq!(without(None), Err(Unavailable::NoCatalog));
    let old = CatalogLexicon::default();
    assert_eq!(without(Some(&old)), Err(Unavailable::NoLinks));
}

#[test]
fn the_catalogs_word_forms_reach_the_lexicon() {
    let example = Example::load();
    let forms = example.lexicon.exceptions();
    assert_eq!(forms.get("fight", word_forms::Form::Past), Some("fought"));
    assert_eq!(
        forms.get("sing", word_forms::Form::PastParticiple),
        Some("sung")
    );
}
