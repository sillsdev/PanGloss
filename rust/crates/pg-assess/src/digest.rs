//! The SHA-256 digests PanGloss identifies grammar sources by.
//!
//! The projection name is part of a digest's preimage, so a v2 projection produces visibly
//! different values from v1's.

use sha2::{Digest, Sha256};
use std::io::{BufWriter, Write};

use crate::jcs::{self, CanonicalSink, JcsError};

/// Hex SHA-256 of raw bytes, prefixed. Used for `sourceSha256` over **exact file bytes** — never
/// `pg_lexicon::grammar_source_fingerprint`, which normalizes CRLF before hashing and would make a
/// Windows-authored source and its Linux checkout hash alike.
pub fn sha256_bytes(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

/// Digest what `write_value` emits under `projection`, binding the projection name into the preimage.
pub(crate) fn digest_with_projection(
    projection: &str,
    write_value: impl FnOnce(&mut ProjectionWriter) -> Result<(), JcsError>,
) -> Result<String, JcsError> {
    let mut out = ProjectionWriter::default();
    out.push_str("{\"projection\":");
    jcs::write_string(projection, &mut out);
    out.push_str(",\"value\":");
    write_value(&mut out)?;
    out.push('}');
    let hash = out.0.into_inner().expect("SHA-256 writes are infallible");
    Ok(format!("sha256:{:x}", hash.finalize()))
}

pub(crate) struct ProjectionWriter(BufWriter<Sha256>);

impl Default for ProjectionWriter {
    fn default() -> Self {
        Self(BufWriter::new(Sha256::new()))
    }
}

impl CanonicalSink for ProjectionWriter {
    fn push_str(&mut self, text: &str) {
        self.0
            .write_all(text.as_bytes())
            .expect("SHA-256 writes are infallible");
    }
}

#[cfg(test)]
mod tests;
