//! Optional `PGMLM1` / `MLV1` hash derivation, byte verification, and non-fatal pack loader (ADR 0038).

use std::sync::Arc;

use pg_grammar::model::Grammar;
use pg_morphlm::FormatError;
use sha2::{Digest, Sha256};

use super::morphlm::{MorphLmRuntime, MorphLmVocab};
use super::{MorphLmReport, MorphLmStatus};

/// Converts a hex SHA-256 string (with optional `"sha256:"` prefix) into 32 raw bytes.
fn decode_hex_32(text: &str) -> Option<[u8; 32]> {
    let hex = text.strip_prefix("sha256:").unwrap_or(text);
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    let bytes = hex.as_bytes();
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = hex_nibble(bytes[2 * i])?;
        let lo = hex_nibble(bytes[2 * i + 1])?;
        *slot = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub(super) fn encode_hex_32(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Derives the 32-byte `grammar_hash` for `PGMLM1` from `semantic_hash` (raw hex when 64 chars, else SHA-256).
pub fn morphlm_grammar_hash(semantic_hash: &str) -> [u8; 32] {
    decode_hex_32(semantic_hash).unwrap_or_else(|| {
        let digest = Sha256::digest(semantic_hash.as_bytes());
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest);
        out
    })
}

/// Derives the 32-byte `vocab_hash` bound into `PGMLM1` headers from `inventory_digest_of(grammar)`.
pub fn morphlm_vocab_hash(grammar: &Grammar) -> Result<[u8; 32], String> {
    let digest = crate::morpheme_stats::inventory_digest_of(grammar)?;
    decode_hex_32(&digest)
        .ok_or_else(|| format!("inventory digest is not a valid SHA-256 hex string: {digest:?}"))
}

/// Validates a `PGMLM1` archive against `semantic_hash` (`Snapshot::grammar_hash()`) and `grammar`.
pub fn verify_morphlm_bytes(
    bytes: &[u8],
    semantic_hash: &str,
    grammar: &Grammar,
) -> Result<(), String> {
    let expected_grammar = morphlm_grammar_hash(semantic_hash);
    let expected_vocab = morphlm_vocab_hash(grammar)?;
    match MorphLmRuntime::from_bytes_verified(bytes, &expected_grammar, &expected_vocab) {
        Ok(_) => Ok(()),
        Err(FormatError::StampMismatch {
            field: "grammar_hash",
            expected,
            got,
        }) => Err(format!(
            "MLM1 grammar_hash mismatch: expected {}, got {} (PGMLM1 binds to Snapshot::grammar_hash() / semanticHash, not `pangloss import --digest`)",
            encode_hex_32(&expected),
            encode_hex_32(&got)
        )),
        Err(FormatError::StampMismatch {
            field,
            expected,
            got,
        }) => Err(format!(
            "MLM1 {field} mismatch: expected {}, got {}",
            encode_hex_32(&expected),
            encode_hex_32(&got)
        )),
        Err(err) => Err(format!("invalid PGMLM1 archive: {err}")),
    }
}

/// Loads and verifies optional `MLM1` bytes (without `MLV1`); mismatches and corrupt payloads degrade to `None`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn load_verified_morphlm(
    bytes: &[u8],
    max_bytes: usize,
    semantic_hash: &str,
    grammar: &Grammar,
) -> (Option<Arc<MorphLmRuntime>>, MorphLmReport) {
    load_verified_morphlm_with_vocab(bytes, max_bytes, None, 0, semantic_hash, grammar)
}

/// Loads and verifies optional `MLM1` and optional `MLV1` bytes; mismatches and corrupt payloads degrade to `None`.
pub(crate) fn load_verified_morphlm_with_vocab(
    bytes: &[u8],
    max_bytes: usize,
    vocab_bytes: Option<&[u8]>,
    max_vocab_bytes: usize,
    semantic_hash: &str,
    grammar: &Grammar,
) -> (Option<Arc<MorphLmRuntime>>, MorphLmReport) {
    let expected_grammar = morphlm_grammar_hash(semantic_hash);
    if bytes.len() > max_bytes {
        return (
            None,
            MorphLmReport {
                status: MorphLmStatus::Ignored,
                grammar_hash: Some(encode_hex_32(&expected_grammar)),
                vocab_hash: None,
                reason: Some("too_large".to_string()),
                message: Some(format!(
                    "MLM1 payload length {} exceeds limit of {max_bytes} byte(s)",
                    bytes.len()
                )),
            },
        );
    }
    let vocab = match vocab_bytes {
        None => None,
        Some(vb) if vb.len() > max_vocab_bytes => {
            return (
                None,
                MorphLmReport {
                    status: MorphLmStatus::Ignored,
                    grammar_hash: Some(encode_hex_32(&expected_grammar)),
                    vocab_hash: None,
                    reason: Some("vocab_too_large".to_string()),
                    message: Some(format!(
                        "MLV1 payload length {} exceeds limit of {max_vocab_bytes} byte(s)",
                        vb.len()
                    )),
                },
            );
        }
        Some(vb) => match MorphLmVocab::from_json_bytes(vb) {
            Ok(v) => Some(v),
            Err(err) => {
                return (
                    None,
                    MorphLmReport {
                        status: MorphLmStatus::Ignored,
                        grammar_hash: Some(encode_hex_32(&expected_grammar)),
                        vocab_hash: None,
                        reason: Some("vocab_format".to_string()),
                        message: Some(err),
                    },
                );
            }
        },
    };
    let expected_vocab = match morphlm_vocab_hash(grammar) {
        Ok(hash) => hash,
        Err(err) => {
            return (
                None,
                MorphLmReport {
                    status: MorphLmStatus::Ignored,
                    grammar_hash: Some(encode_hex_32(&expected_grammar)),
                    vocab_hash: None,
                    reason: Some("vocab_hash_unavailable".to_string()),
                    message: Some(err),
                },
            );
        }
    };
    match MorphLmRuntime::from_bytes_verified(bytes, &expected_grammar, &expected_vocab) {
        Ok(runtime) => {
            let runtime = match vocab.as_ref() {
                Some(v) => runtime.with_lexicon(grammar).with_vocab(grammar, v),
                None => runtime.with_lexicon(grammar),
            };
            (
                Some(Arc::new(runtime)),
                MorphLmReport {
                    status: MorphLmStatus::Loaded,
                    grammar_hash: Some(encode_hex_32(&expected_grammar)),
                    vocab_hash: Some(encode_hex_32(&expected_vocab)),
                    reason: None,
                    message: None,
                },
            )
        }
        Err(FormatError::StampMismatch {
            field,
            expected,
            got,
        }) => (
            None,
            MorphLmReport {
                status: MorphLmStatus::Mismatch,
                grammar_hash: Some(encode_hex_32(&if field == "grammar_hash" {
                    got
                } else {
                    expected_grammar
                })),
                vocab_hash: Some(encode_hex_32(&if field == "vocab_hash" {
                    got
                } else {
                    expected_vocab
                })),
                reason: Some(field.to_string()),
                message: Some(format!(
                    "MLM1 {field} mismatch: expected {}, got {}",
                    encode_hex_32(&expected),
                    encode_hex_32(&got)
                )),
            },
        ),
        Err(err) => (
            None,
            MorphLmReport {
                status: MorphLmStatus::Ignored,
                grammar_hash: Some(encode_hex_32(&expected_grammar)),
                vocab_hash: Some(encode_hex_32(&expected_vocab)),
                reason: Some("format".to_string()),
                message: Some(err.to_string()),
            },
        ),
    }
}
