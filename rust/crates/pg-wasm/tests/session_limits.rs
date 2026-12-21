//! A host cannot make the builder allocate without bound: every count and size has a named limit, and passing it is an error value with a code, never an abort.

use pg_wasm::session::{
    PanGlossSessionBuilder, MAX_DICTIONARY_BYTES, MAX_GRAMMAR_XML_BYTES, MAX_SESSION_DICTIONARIES,
    MAX_SESSION_DOCUMENT_BYTES, MAX_SESSION_GRAMMARS, MAX_SESSION_INPUT_BYTES,
};

const XML: &str = include_str!("../../pg-parse/tests/data/trace-family.xml");

fn code<T>(result: Result<T, pg_lexicon::StructuredError>) -> String {
    match result {
        Ok(_) => panic!("expected a refusal"),
        Err(e) => e.code,
    }
}

#[test]
fn the_ninth_grammar_is_refused_with_a_code() {
    let mut builder = PanGlossSessionBuilder::new();
    for _ in 0..MAX_SESSION_GRAMMARS {
        builder = builder.grammar_xml(XML, None).unwrap();
    }
    assert_eq!(
        code(builder.grammar_xml(XML, None)),
        "session_limit_exceeded"
    );
}

#[test]
fn a_grammar_document_over_its_limit_is_refused_before_it_is_parsed() {
    let big = "x".repeat(MAX_GRAMMAR_XML_BYTES + 1);
    assert_eq!(
        code(PanGlossSessionBuilder::new().grammar_xml(&big, None)),
        "session_limit_exceeded"
    );
}

#[test]
fn a_dictionary_over_its_limit_or_past_the_count_is_refused() {
    let big = "x".repeat(MAX_DICTIONARY_BYTES + 1);
    assert_eq!(
        code(PanGlossSessionBuilder::new().dictionary("aa", "", &big, "{}", None)),
        "session_limit_exceeded"
    );
}

#[test]
fn the_ninth_dictionary_is_refused_with_a_code() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../pg-service/tests/data/dict");
    let text = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
    let (aff, dic, manifest) = (text("zz.aff"), text("zz.dic"), text("zz.pgdict.json"));
    let mut builder = PanGlossSessionBuilder::new();
    // The same language eight times is a clash at `build`, not at `addDictionary`.
    for _ in 0..MAX_SESSION_DICTIONARIES {
        builder = builder
            .dictionary("zz", &aff, &dic, &manifest, None)
            .unwrap();
    }
    assert_eq!(
        code(builder.dictionary("zz", &aff, &dic, &manifest, None)),
        "session_limit_exceeded"
    );
}

/// Four documents of the per-document limit fill the session total exactly; one byte more is refused, whatever it is.
fn full_session() -> PanGlossSessionBuilder {
    let part = "x".repeat(MAX_GRAMMAR_XML_BYTES);
    let mut builder = PanGlossSessionBuilder::new();
    for _ in 0..MAX_SESSION_INPUT_BYTES / MAX_GRAMMAR_XML_BYTES {
        builder = builder.grammar_xml(&part, None).unwrap();
    }
    builder
}

#[test]
fn the_session_total_bounds_the_sum_of_inputs() {
    assert_eq!(
        code(full_session().grammar_xml("<a/>", None)),
        "session_limit_exceeded"
    );
}

#[test]
fn a_pack_counts_toward_the_session_total_before_it_is_read() {
    // Eight bytes that are not a pack: the refusal is the limit's, not the container's.
    assert_eq!(
        code(full_session().pack(&[0u8; 8], None)),
        "session_limit_exceeded"
    );
}

#[test]
fn sources_and_text_policy_documents_are_bounded_at_build() {
    let big = "x".repeat(MAX_SESSION_DOCUMENT_BYTES + 1);
    let with = |b: PanGlossSessionBuilder| b.grammar_xml(XML, None).unwrap();
    assert_eq!(
        code(
            with(PanGlossSessionBuilder::new())
                .with_sources(&big)
                .open()
        ),
        "session_limit_exceeded"
    );
    assert_eq!(
        code(
            with(PanGlossSessionBuilder::new())
                .with_text_policy(&big)
                .open()
        ),
        "session_limit_exceeded"
    );
}
