//! The lexicon catalog keeps complex-form links, abstract lexeme forms and MSA features, over the invented word-translation project.

use std::path::Path;

use pg_grammar::catalog::{CatalogEntry, CatalogLexicon};
use pg_grammar::compile::test_support::compile_grammar;

fn catalog() -> CatalogLexicon {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/word-translation.fwdata");
    let (snapshot, _) = pg_fwdata::import_file(&path).expect("the example project imports");
    let (grammar, _) = compile_grammar(&snapshot).expect("the example project compiles");
    grammar.lexicon_catalog.expect("a project has a catalog")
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
fn a_variant_link_is_not_a_complex_form_link_and_features_are_kept() {
    let catalog = catalog();
    assert!(entry(&catalog, "wem").1.complex_form_links.is_empty());
    assert!(catalog
        .entries
        .values()
        .flat_map(|e| &e.msas)
        .any(|msa| msa.features.is_some()));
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
