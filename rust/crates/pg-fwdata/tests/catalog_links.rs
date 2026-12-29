//! The lexicon catalog keeps complex-form links and abstract lexeme forms, over the invented word-translation project.

use std::path::Path;

use pg_grammar::catalog::{CatalogEntry, CatalogLexicon};
use pg_grammar::compile::test_support::compile_grammar;
use pg_snapshot::{EntryRef, Snapshot};

fn snapshot() -> Snapshot {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/word-translation.fwdata");
    let (snapshot, _) = pg_fwdata::import_file(&path).expect("the example project imports");
    snapshot
}

fn compiled(snapshot: &Snapshot) -> CatalogLexicon {
    let (grammar, _) = compile_grammar(snapshot).expect("the example project compiles");
    grammar.lexicon_catalog.expect("a project has a catalog")
}

fn catalog() -> CatalogLexicon {
    compiled(&snapshot())
}

fn entry<'a>(catalog: &'a CatalogLexicon, form: &str) -> (&'a str, &'a CatalogEntry) {
    catalog
        .entries
        .iter()
        .find(|(_, e)| e.lexeme_form.values().any(|v| v == form))
        .map(|(id, e)| (id.as_str(), e))
        .unwrap_or_else(|| panic!("no entry {form}"))
}

#[test]
fn a_complex_form_keeps_its_components_in_order_and_its_abstract_form() {
    let catalog = catalog();
    assert!(catalog.links_kept);
    let (_, fight) = entry(&catalog, "vropab");
    assert!(fight.is_abstract);
    assert_eq!(fight.complex_form_links.len(), 1);
    let parts = [entry(&catalog, "vrop").0, entry(&catalog, "ab").0];
    assert_eq!(fight.complex_form_links[0].components, parts);
    let (_, stem) = entry(&catalog, "vrop");
    assert!(!stem.is_abstract && stem.complex_form_links.is_empty());
}

#[test]
fn a_variant_link_is_not_a_complex_form_link() {
    let catalog = catalog();
    assert!(entry(&catalog, "wem").1.complex_form_links.is_empty());
}

/// A pack made before links were kept loads, and says it has none.
#[test]
fn a_catalog_without_the_link_fields_loads_and_writes_none_back() {
    let old = r#"{"entries":{"e":{"morphType":"stem","msas":[{"id":"m","kind":"stem"}]}}}"#;
    let catalog: CatalogLexicon = serde_json::from_str(old).expect("an old catalog loads");
    assert!(!catalog.links_kept);
    let entry = &catalog.entries["e"];
    assert!(entry.complex_form_links.is_empty() && !entry.is_abstract);
    assert_eq!(serde_json::to_string(&catalog).expect("serializes"), old);
}

#[test]
fn an_entry_whose_lexeme_form_is_missing_is_not_abstract_by_its_last_allomorph() {
    let mut snapshot = snapshot();
    let fight = entry(&catalog(), "vropab").0.to_string();
    snapshot.lexicon.missing_lexeme_forms.insert(fight.clone());
    let entry = &compiled(&snapshot).entries[&fight];
    assert!(!entry.is_abstract && entry.lexeme_form.is_empty());
}

/// FieldWorks stores a complex form with no complex-form type as it stores a variant.
#[test]
fn a_complex_form_without_a_type_keeps_its_link() {
    let mut snapshot = snapshot();
    let fight = entry(&catalog(), "vropab").0.to_string();
    let untyped = snapshot
        .lexicon
        .entries
        .iter_mut()
        .find(|e| e.guid == fight)
        .expect("the entry is in the snapshot");
    for entry_ref in &mut untyped.entry_refs {
        let EntryRef::ComplexForm {
            guid,
            ref_type,
            component_lexemes,
            ..
        } = entry_ref.clone()
        else {
            panic!("the example types its complex forms");
        };
        *entry_ref = EntryRef::Variant {
            guid,
            ref_type,
            component_lexemes,
            variant_entry_types: Vec::new(),
        };
    }
    assert_eq!(
        compiled(&snapshot).entries[&fight].complex_form_links.len(),
        1
    );
}
