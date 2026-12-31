//! Fixed-size header guarding non-self-describing section payloads.
//!
//! Layout (44 bytes, little-endian):
//! - `0..4`: magic (`b"PGPL"`)
//! - `4`: encoding tag (`PayloadEncoding`)
//! - `5..8`: reserved zero bytes
//! - `8..12`: format version (`u32` LE)
//! - `12..44`: SHA-256 type fingerprint (`[u8; 32]`)

use sha2::{Digest, Sha256};

use crate::format::PgPackError;

/// Magic bytes opening a versioned, type-fingerprinted section payload.
pub const PAYLOAD_HEADER_MAGIC: [u8; 4] = *b"PGPL";
/// Byte length of the encoded payload header.
pub const PAYLOAD_HEADER_LEN: usize = 44;

const FINGERPRINT_DOMAIN: &[u8] = b"pangloss.payload-type-fingerprint.v1\0";

/// Wire encoding carried after a payload header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PayloadEncoding {
    Json = 1,
    Postcard = 2,
}

impl PayloadEncoding {
    /// Parses a raw encoding byte, rejecting unknown values.
    pub const fn from_byte(value: u8) -> Result<Self, PgPackError> {
        match value {
            1 => Ok(Self::Json),
            2 => Ok(Self::Postcard),
            found => Err(PgPackError::UnknownPayloadEncoding { found }),
        }
    }

    /// Returns the wire tag byte for this encoding.
    pub const fn as_byte(self) -> u8 {
        self as u8
    }
}

/// Version and schema-fingerprint metadata prefixed to a binary section payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PayloadHeader {
    pub encoding: PayloadEncoding,
    pub format_version: u32,
    pub type_fingerprint: [u8; 32],
}

/// Derives a deterministic SHA-256 type fingerprint from a canonical schema descriptor.
pub fn type_fingerprint(schema_descriptor: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(FINGERPRINT_DOMAIN);
    hasher.update((schema_descriptor.len() as u64).to_le_bytes());
    hasher.update(schema_descriptor.as_bytes());
    hasher.finalize().into()
}

/// Encodes a payload header into its fixed 44-byte representation.
pub fn encode_payload_header(header: PayloadHeader) -> [u8; PAYLOAD_HEADER_LEN] {
    let mut out = [0u8; PAYLOAD_HEADER_LEN];
    out[0..4].copy_from_slice(&PAYLOAD_HEADER_MAGIC);
    out[4] = header.encoding.as_byte();
    out[8..12].copy_from_slice(&header.format_version.to_le_bytes());
    out[12..44].copy_from_slice(&header.type_fingerprint);
    out
}

/// Wraps encoded body bytes with a fixed payload header.
pub fn wrap_payload(header: PayloadHeader, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(PAYLOAD_HEADER_LEN + body.len());
    out.extend_from_slice(&encode_payload_header(header));
    out.extend_from_slice(body);
    out
}

/// Decodes the leading payload header without allocating and returns the remaining body slice.
pub fn decode_payload_header(bytes: &[u8]) -> Result<(PayloadHeader, &[u8]), PgPackError> {
    if bytes.len() < PAYLOAD_HEADER_LEN {
        return Err(PgPackError::TooShort {
            what: "payload header",
            expected: PAYLOAD_HEADER_LEN,
            available: bytes.len(),
        });
    }
    let found_magic: [u8; 4] = bytes[0..4].try_into().unwrap();
    if found_magic != PAYLOAD_HEADER_MAGIC {
        return Err(PgPackError::BadPayloadMagic {
            expected: PAYLOAD_HEADER_MAGIC,
            found: found_magic,
        });
    }
    let encoding = PayloadEncoding::from_byte(bytes[4])?;
    let reserved: [u8; 3] = bytes[5..8].try_into().unwrap();
    if reserved != [0u8; 3] {
        return Err(PgPackError::NonZeroPayloadReserved { reserved });
    }
    let format_version = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    let type_fingerprint: [u8; 32] = bytes[12..44].try_into().unwrap();
    Ok((
        PayloadHeader {
            encoding,
            format_version,
            type_fingerprint,
        },
        &bytes[PAYLOAD_HEADER_LEN..],
    ))
}

/// Decodes and validates a payload header against expected encoding, version, and fingerprint.
pub fn validate_payload_header(
    bytes: &[u8],
    expected_encoding: PayloadEncoding,
    expected_version: u32,
    expected_fingerprint: [u8; 32],
) -> Result<&[u8], PgPackError> {
    let (header, body) = decode_payload_header(bytes)?;
    if header.encoding != expected_encoding {
        return Err(PgPackError::PayloadEncodingMismatch {
            expected: expected_encoding.as_byte(),
            found: header.encoding.as_byte(),
        });
    }
    if header.format_version != expected_version {
        return Err(PgPackError::PayloadVersionMismatch {
            expected: expected_version,
            found: header.format_version,
        });
    }
    if header.type_fingerprint != expected_fingerprint {
        return Err(PgPackError::PayloadTypeFingerprintMismatch);
    }
    Ok(body)
}

#[cfg(test)]
mod tests;
