use super::*;

#[test]
fn sha256_bytes_is_exact_and_does_not_normalize_line_endings() {
    // The whole reason `sourceSha256` cannot reuse `pg_lexicon::grammar_source_fingerprint`.
    assert_ne!(sha256_bytes(b"a\r\nb"), sha256_bytes(b"a\nb"));
}
