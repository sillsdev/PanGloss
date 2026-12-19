//! Versioned, bounded binary codec for [`CascadeLayers`](crate::CascadeLayers).
//!
//! Format version 1 stores a fixed magic header (`b"PGCL"`), a little-endian `u32` version
//! (`CASCADE_CODEC_VERSION`), cascade metadata (`supplied_roots`, `char_ids`, `names`, `layers`,
//! `phonology`), and each `NfaLayer` with its `TokenSet`s, image tables, arcs, states, and optional
//! `sites` layer. All integers are little-endian and all length prefixes are validated against both
//! remaining input bytes and `DecodeLimits` before any vector allocation.

use std::fmt;

mod decode;
mod encode;

#[cfg(test)]
mod tests;

pub(crate) use decode::decode_cascade_bytes;
pub(crate) use encode::encode_cascade_into;

/// Binary format version written and accepted by `CascadeLayers::encode_bytes` and `decode_bytes`.
pub const CASCADE_CODEC_VERSION: u32 = 1;

const MAGIC: [u8; 4] = *b"PGCL";
const MAX_SITES_DEPTH: usize = 8;

/// WASM structural ceilings bound alongside `PackLimits::untrusted_wasm()`.
pub const WASM_MAX_LAYERS: usize = 16_384;
pub const WASM_MAX_STATES: usize = 2_000_000;
pub const WASM_MAX_ARCS: usize = 8_000_000;

/// Allocation and structural ceilings enforced while decoding a `CascadeLayers` payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeLimits {
    pub max_bytes: usize,
    pub max_layers: usize,
    pub max_states: usize,
    pub max_arcs: usize,
}

impl DecodeLimits {
    /// Returns default structural ceilings with `max_bytes` capped at the given byte budget.
    pub fn bounded(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            ..Self::default()
        }
    }

    /// Returns native ceilings bound from a pack's `max_screen_bytes`.
    pub fn for_native(max_screen_bytes: usize) -> Self {
        Self::bounded(max_screen_bytes)
    }

    /// Returns WASM ceilings bound from a pack's `max_screen_bytes` (`16_384` layers, `2M` states, `8M` arcs).
    pub fn for_wasm(max_screen_bytes: usize) -> Self {
        Self {
            max_bytes: max_screen_bytes,
            max_layers: WASM_MAX_LAYERS,
            max_states: WASM_MAX_STATES,
            max_arcs: WASM_MAX_ARCS,
        }
    }
}

impl Default for DecodeLimits {
    fn default() -> Self {
        Self {
            max_bytes: 256 * 1024 * 1024,
            max_layers: 65_536,
            max_states: 16_000_000,
            max_arcs: 64_000_000,
        }
    }
}

/// Typed failure returned by `CascadeLayers::decode_bytes` on malformed, corrupt, or oversized input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodecError {
    BadMagic,
    UnsupportedVersion(u32),
    Truncated,
    TrailingBytes,
    LimitExceeded {
        kind: &'static str,
        value: usize,
        limit: usize,
    },
    InvalidBool(u8),
    InvalidChar(u32),
    UnsortedKeys,
    InvalidUtf8,
    InvalidDiscriminant {
        kind: &'static str,
        value: u8,
    },
    InvalidTag(u32),
    InvalidState {
        state: u32,
        state_count: usize,
    },
    InvalidToken {
        token: u32,
        universe: u32,
    },
    InvalidIndex {
        kind: &'static str,
        index: u32,
        len: usize,
    },
    InvalidLayer(&'static str),
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CodecError::BadMagic => write!(f, "invalid cascade magic bytes"),
            CodecError::UnsupportedVersion(v) => write!(f, "unsupported cascade codec version {v}"),
            CodecError::Truncated => write!(f, "unexpected end of cascade payload"),
            CodecError::TrailingBytes => {
                write!(f, "unexpected trailing bytes after cascade payload")
            }
            CodecError::LimitExceeded { kind, value, limit } => {
                write!(f, "cascade {kind} count {value} exceeds limit {limit}")
            }
            CodecError::InvalidBool(v) => write!(f, "invalid boolean byte {v:#04x}"),
            CodecError::InvalidChar(cp) => write!(f, "invalid Unicode scalar value {cp:#x}"),
            CodecError::UnsortedKeys => write!(f, "cascade map keys are out of canonical order"),
            CodecError::InvalidUtf8 => write!(f, "invalid UTF-8 in cascade layer name"),
            CodecError::InvalidDiscriminant { kind, value } => {
                write!(f, "invalid {kind} discriminant {value}")
            }
            CodecError::InvalidTag(raw) => write!(f, "invalid tag word {raw:#010x}"),
            CodecError::InvalidState { state, state_count } => {
                write!(f, "state {state} out of range for {state_count} states")
            }
            CodecError::InvalidToken { token, universe } => {
                write!(f, "token {token} out of range for universe 0..{universe}")
            }
            CodecError::InvalidIndex { kind, index, len } => {
                write!(f, "{kind} index {index} out of range for length {len}")
            }
            CodecError::InvalidLayer(msg) => write!(f, "invalid cascade layer: {msg}"),
        }
    }
}

impl std::error::Error for CodecError {}
